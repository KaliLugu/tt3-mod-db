//! Lecture et contrôle d'un mod en .zip. Rien n'est extrait ici.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufReader, Cursor, Read, Seek},
    path::Path,
    sync::Arc,
};

use image::{ImageFormat, ImageReader};
use zip::ZipArchive;

use crate::{
    i18n::{fill, tx},
    library::ModInfo,
    manifest::Manifest,
};

const MAX_LISTED_FILES: usize = 200;
/// Pour ce qui est lu en mémoire ; les fichiers du jeu sont copiés au fil de l'eau.
const MAX_READ: u64 = 256 << 20;
const MAX_IMAGE: u64 = 1 << 20;

/// Un fichier du jeu, désigné comme dans un mod : `COMMON/…`, `WIN32/…` ou `RACINE/…`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GamePath {
    /// En majuscules : les chemins ne tiennent pas compte de la casse.
    pub key: String,
    pub parts: Vec<String>,
}

impl GamePath {
    /// `None` si un mod de ce format n'a pas le droit d'y toucher.
    pub fn parse(path: &str, format: i64) -> Option<Self> {
        let parts: Vec<String> = path.split(['/', '\\']).map(str::to_owned).collect();
        // Windows ignore les points et les espaces finaux : « TT3.exe. » serait TT3.exe.
        let safe = |part: &String| {
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && !part.contains(|c: char| c.is_control() || "<>:\"|?*".contains(c))
        };
        if parts.len() < 2 || !parts.iter().all(safe) {
            return None;
        }
        let key = parts.join("/").to_uppercase();
        let (top, rest) = key.split_once('/')?;
        let first = rest.split('/').next()?;
        let allowed = match top {
            "COMMON" => true,
            "WIN32" => first != "PKG",
            "RACINE" => {
                format >= 2
                    && !["COMMON", "WIN32", "TROPHY-LOADER"].contains(&first)
                    && !rest.ends_with(".EXE")
                    && !rest.ends_with(".DLL")
            }
            _ => false,
        };
        allowed.then_some(Self { key, parts })
    }
}

/// Un fichier de `fichiers/`.
pub struct GameFile {
    pub path: GamePath,
    pub index: usize,
    pub size: u64,
    pub crc: u32,
}

pub struct Archive {
    zip: ZipArchive<BufReader<File>>,
    pub manifest: Arc<Manifest>,
    entries: Entries,
    pub game_files: Vec<GameFile>,
}

impl Archive {
    pub fn open(path: &Path) -> Result<Self, String> {
        let label = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let file = File::open(path)
            .map_err(|e| fill(tx().err_open, &[("name", &label), ("err", &e.to_string())]))?;
        let zip = ZipArchive::new(BufReader::new(file))
            .map_err(|_| fill(tx().err_not_zip, &[("name", &label)]))?;
        Self::read(zip).map_err(|e| fill(tx().err_mod, &[("name", &label), ("err", &e)]))
    }

    fn read(mut zip: ZipArchive<BufReader<File>>) -> Result<Self, String> {
        let (names, entries) = list(&zip)?;
        let manifest = read_manifest(&mut zip, &entries)?;

        let mut game_files = Vec::new();
        for (index, name) in &names {
            let Some(("fichiers", _)) = name.to_lowercase().split_once('/') else { continue };
            let path = GamePath::parse(&name["fichiers/".len()..], manifest.format)
                .ok_or_else(|| fill(tx().err_path, &[("path", name)]))?;
            if game_files.iter().any(|file: &GameFile| file.path.key == path.key) {
                return Err(fill(tx().err_duplicate, &[("path", name)]));
            }
            let entry = zip.by_index_raw(*index).map_err(|e| e.to_string())?;
            game_files.push(GameFile {
                path,
                index: *index,
                size: entry.size(),
                crc: entry.crc32(),
            });
        }

        let mut archive = Self { zip, manifest: Arc::new(manifest), entries, game_files };
        archive.check_dlls()?;
        archive.check_images()?;
        Ok(archive)
    }

    /// Les DLL de `natif/` et celles déclarées doivent être les mêmes.
    fn check_dlls(&self) -> Result<(), String> {
        let declared: Vec<String> = match &self.manifest.dll {
            Some(dll) => dll.added.iter().map(|dll| normal(&dll.file)).collect(),
            None => return Ok(()),
        };
        let is_dll = |name: &&String| name.starts_with("natif/") && name.ends_with(".dll");
        let undeclared = self.entries.keys().filter(is_dll).find(|name| !declared.contains(name));
        let missing =
            declared.iter().find(|name| !is_dll(name) || !self.entries.contains_key(name.as_str()));
        match undeclared.or(missing) {
            Some(name) => Err(fill(tx().err_dll, &[("path", name)])),
            None => Ok(()),
        }
    }

    fn check_images(&mut self) -> Result<(), String> {
        let manifest = self.manifest.clone();
        for (path, ratio) in [(&manifest.icon, 1), (&manifest.banner, 4)] {
            let Some(path) = path else { continue };
            let readable = !normal(path).starts_with("fichiers/")
                && self.image(path).is_some_and(|bytes| {
                    let Ok(reader) = ImageReader::new(Cursor::new(bytes)).with_guessed_format()
                    else {
                        return false;
                    };
                    let format_ok = match reader.format() {
                        Some(ImageFormat::Png) => true,
                        Some(ImageFormat::Jpeg) => ratio == 4,
                        _ => false,
                    };
                    format_ok
                        && reader.into_dimensions().is_ok_and(|(w, h)| h > 0 && w == h * ratio)
                });
            if !readable {
                return Err(fill(tx().err_image, &[("path", path)]));
            }
        }
        Ok(())
    }

    pub fn image(&mut self, path: &str) -> Option<Vec<u8>> {
        let index = *self.entries.get(&normal(path))?;
        read_entry(&mut self.zip, index, MAX_IMAGE).ok()
    }

    /// Un fichier du mod lui-même (`setup.lua`, `lua/…`, `donnees/…`), s'il existe.
    pub fn file(&mut self, path: &str) -> Result<Option<Vec<u8>>, String> {
        match self.entries.get(&normal(path)) {
            Some(index) => read_entry(&mut self.zip, *index, MAX_READ).map(Some),
            None => Ok(None),
        }
    }

    pub fn entry(&mut self, index: usize) -> Result<impl Read + '_, String> {
        self.zip.by_index(index).map_err(|e| e.to_string())
    }

    pub fn read_game_file(&mut self, index: usize) -> Result<Vec<u8>, String> {
        read_entry(&mut self.zip, index, MAX_READ)
    }

    /// Change dès que le contenu du mod change.
    fn digest(&mut self) -> u32 {
        let mut hasher = crc32fast::Hasher::new();
        for (name, index) in &self.entries {
            hasher.update(name.as_bytes());
            if let Ok(entry) = self.zip.by_index_raw(*index) {
                hasher.update(&entry.crc32().to_le_bytes());
            }
        }
        hasher.finalize()
    }
}

fn normal(path: &str) -> String {
    path.replace('\\', "/").to_lowercase()
}

/// Ni les dossiers, ni les fichiers que macOS ajoute à ses zips.
fn is_content(name: &str) -> bool {
    !name.ends_with('/') && !name.starts_with("__MACOSX/") && !name.ends_with(".DS_Store")
}

/// Numéro dans le zip, par chemin en minuscules.
type Entries = BTreeMap<String, usize>;

/// Les fichiers du mod, avec leur chemin depuis le dossier de `mod.toml`.
fn list<R: Read + Seek>(zip: &ZipArchive<R>) -> Result<(Vec<(usize, String)>, Entries), String> {
    let mut names: Vec<(usize, String)> = (0..zip.len())
        .filter_map(|i| Some((i, zip.name_for_index(i)?.replace('\\', "/"))))
        .filter(|(_, name)| is_content(name))
        .collect();

    // Le mod peut être rangé dans un unique dossier.
    let mut roots = names
        .iter()
        .filter_map(|(_, name)| name.strip_suffix("mod.toml"))
        .filter(|root| root.is_empty() || root.find('/') == Some(root.len() - 1));
    let root = match (roots.next(), roots.next()) {
        (Some(root), None) => root.to_owned(),
        _ => return Err(tx().err_no_manifest.to_owned()),
    };
    names.retain(|(_, name)| name.starts_with(&root));

    let mut entries = Entries::new();
    for (index, name) in &mut names {
        name.drain(..root.len());
        if entries.insert(name.to_lowercase(), *index).is_some() {
            return Err(fill(tx().err_duplicate, &[("path", name)]));
        }
    }
    Ok((names, entries))
}

fn read_manifest<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    entries: &Entries,
) -> Result<Manifest, String> {
    let text = read_entry(zip, entries["mod.toml"], MAX_IMAGE)?;
    let text = String::from_utf8(text).map_err(|_| "mod.toml: UTF-8".to_owned())?;
    Manifest::parse(text.trim_start_matches('\u{feff}')).map_err(|e| format!("mod.toml : {e}"))
}

/// Ce qu'un mod montre de lui. Ne lit que le sommaire du zip et deux fichiers : il peut
/// être à distance.
pub struct Preview {
    pub manifest: Manifest,
    pub banner: Option<Vec<u8>>,
}

pub fn preview(zip: impl Read + Seek) -> Result<Preview, String> {
    let mut zip = ZipArchive::new(zip).map_err(|e| e.to_string())?;
    let (_, entries) = list(&zip)?;
    let manifest = read_manifest(&mut zip, &entries)?;
    let banner = manifest.banner.as_ref().and_then(|path| entries.get(&normal(path)));
    let banner = banner.and_then(|index| read_entry(&mut zip, *index, MAX_IMAGE).ok());
    Ok(Preview { manifest, banner })
}

fn read_entry<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    index: usize,
    max: u64,
) -> Result<Vec<u8>, String> {
    let entry = zip.by_index(index).map_err(|e| e.to_string())?;
    let name = entry.name().to_owned();
    let mut bytes = Vec::new();
    entry.take(max + 1).read_to_end(&mut bytes).map_err(|e| format!("{name} : {e}"))?;
    if bytes.len() as u64 > max {
        return Err(fill(tx().err_too_big, &[("path", &name)]));
    }
    Ok(bytes)
}

pub fn read_info(path: &Path) -> Result<ModInfo, String> {
    let mut archive = Archive::open(path)?;
    let size = path.metadata().map(|m| m.len()).unwrap_or(0);
    let mut files: Vec<String> =
        archive.zip.file_names().filter(|name| is_content(name)).map(str::to_owned).collect();
    files.sort();
    let file_count = files.len();
    files.truncate(MAX_LISTED_FILES);
    Ok(ModInfo {
        name: archive.manifest.name.clone(),
        size,
        files,
        file_count,
        digest: archive.digest(),
        manifest: Some(archive.manifest),
    })
}

/// Écrit un zip, pour les tests des autres modules aussi.
#[cfg(test)]
pub fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    for (name, content) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(content).unwrap();
    }
    zip.finish().unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOML: &[u8] =
        b"format = 2\nid = \"m\"\nnom = \"M\"\nversion = \"1\"\ndescription = \"d\"\n[dll]\n";

    fn open(test: &str, files: &[(&str, &[u8])]) -> Result<ModInfo, String> {
        let path = std::env::temp_dir().join(format!("trophy-{}-{test}.zip", std::process::id()));
        write_zip(&path, files);
        let info = read_info(&path);
        std::fs::remove_file(path).unwrap();
        info
    }

    #[test]
    fn reads_a_mod_even_in_a_folder() {
        let info = open(
            "dossier",
            &[("m/mod.toml", TOML), ("m/fichiers/WIN32/A.PLM", b"x"), ("__MACOSX/mod.toml", b"")],
        )
        .unwrap();
        assert_eq!((info.name.as_str(), info.file_count), ("M", 2));
    }

    #[test]
    fn refuses_what_breaks_the_format() {
        let with = |test, name| open(test, &[("mod.toml", TOML), (name, b"x")]);
        assert!(open("sans", &[("a.txt", b"x")]).is_err());
        assert!(open("deux", &[("a/mod.toml", TOML), ("b/mod.toml", TOML)]).is_err());
        assert!(with("ok", "fichiers/RACINE/a.ini").is_ok());
        assert!(with("exe", "fichiers/RACINE/a.DLL").is_err());
        assert!(with("remonte", "fichiers/WIN32/../a").is_err());
        assert!(with("ailleurs", "fichiers/Autre/a").is_err());
        assert!(with("natif", "natif/a.dll").is_err());
        let twice: [(&str, &[u8]); 3] =
            [("mod.toml", TOML), ("fichiers/WIN32/a", b"x"), ("fichiers/win32/A", b"x")];
        assert!(open("casse", &twice).is_err());
    }

    #[test]
    fn game_paths_stay_where_mods_belong() {
        assert_eq!(GamePath::parse("Common\\a/B.lua", 1).unwrap().key, "COMMON/A/B.LUA");
        for path in [
            "COMMON",
            "/COMMON/a",
            "COMMON//a",
            "WIN32/PKG/CHUNK_0/X.PKG",
            "RACINE/TT3.exe",
            "RACINE/TT3.exe.",
            "RACINE/TT3.exe ",
            "RACINE/a:b",
            "RACINE/WIN32/PKG/X",
            "RACINE/trophy-loader/etat.json",
        ] {
            assert_eq!(GamePath::parse(path, 2), None, "{path}");
        }
        assert_eq!(GamePath::parse("RACINE/a.ini", 1), None);
    }
}
