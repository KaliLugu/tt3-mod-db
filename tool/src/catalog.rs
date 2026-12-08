//! From the listed repositories to `index.json` and the table in `README.md`.
//!
//! Only links and what identifies a mod are written. Archives are downloaded to be
//! checked, then thrown away; those already in the index are not downloaded again.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
};

use serde::{Deserialize, Serialize};

use crate::db::{read_json, write_json, Db, Error, Repo};

const SCHEMA: u32 = 1;
const START: &str = "<!-- catalog:start -->\n";
const END: &str = "<!-- catalog:end -->";
const MAX_ZIPS: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub version: String,
    /// Version of the mod format.
    pub format: i64,
    /// Owner of the repository.
    pub author: String,
    pub repo: String,
    pub tag: String,
    /// GitHub's id for the file, greater for newer files.
    pub asset: u64,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    /// `YYYY-MM-DD`
    pub published: String,
    pub dependencies: Vec<Need>,
    /// Contains DLLs.
    pub native: bool,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Need {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_min: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Index {
    schema: u32,
    mods: Vec<Entry>,
}

#[derive(Clone)]
pub struct Asset {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub url: String,
    pub updated: String,
}

pub struct Release {
    /// Current `owner/name` of the repository.
    pub repo: String,
    pub tag: String,
    pub assets: Vec<Asset>,
}

/// What a checked archive says about itself.
#[derive(Clone)]
pub struct Checked {
    pub id: String,
    pub name: String,
    pub version: String,
    pub format: i64,
    pub dependencies: Vec<Need>,
    pub native: bool,
    pub sha256: String,
}

/// GitHub, or a fake one in the tests. The outer errors are network problems.
pub trait Source {
    /// Latest release, `None` if the repository or the release is gone.
    fn latest(&self, repo_id: u64) -> Result<Option<Release>, String>;
    fn check(&self, asset: &Asset) -> Result<Result<Checked, String>, String>;
    fn is_alive(&self, url: &str) -> Result<bool, String>;
}

/// What the latest release of a repository gives.
#[derive(Default)]
pub struct Found {
    pub entries: Vec<Entry>,
    /// Why some archives were left out.
    pub problems: Vec<String>,
    /// Some mods contain DLLs, and no maintainer allowed it yet.
    pub needs_review: bool,
}

/// Reads the latest release of `repo` and reserves the ids of its new mods.
/// `taken`: ids of other repositories. `old`: current entries of this one.
pub fn collect(
    source: &dyn Source,
    repo_id: u64,
    repo: &mut Repo,
    taken: &HashSet<String>,
    old: &[Entry],
) -> Result<Found, String> {
    let mut found = Found::default();
    let Some(release) = source.latest(repo_id)? else {
        found.problems.push("no public release found".into());
        return Ok(found);
    };
    repo.repo = release.repo.clone();
    let author = release.repo.split('/').next().unwrap_or_default();

    let zips = release.assets.iter().filter(|a| a.name.to_lowercase().ends_with(".zip"));
    let mut zips: Vec<&Asset> = zips.collect();
    zips.sort_by_key(|asset| asset.id);
    if zips.is_empty() {
        found.problems.push(format!("no `.zip` file in the release {}", code(&release.tag)));
    }
    if zips.len() > MAX_ZIPS {
        found.problems.push(format!("only the first {MAX_ZIPS} `.zip` files are read"));
        zips.truncate(MAX_ZIPS);
    }
    for asset in zips {
        let known = old.iter().find(|entry| entry.asset == asset.id && entry.size == asset.size);
        let checked = match known {
            Some(entry) => Ok(Checked {
                id: entry.id.clone(),
                name: entry.name.clone(),
                version: entry.version.clone(),
                format: entry.format,
                dependencies: entry.dependencies.clone(),
                native: entry.native,
                sha256: entry.sha256.clone(),
            }),
            None => source.check(asset)?,
        };
        let mut skip = |why: &str| found.problems.push(format!("{}: {why}", code(&asset.name)));
        let checked = match checked {
            Ok(checked) => checked,
            Err(why) => {
                skip(&why);
                continue;
            }
        };
        if taken.contains(&checked.id) {
            skip(&format!("the mod id {} is not available, choose another one", code(&checked.id)));
            continue;
        }
        if found.entries.iter().any(|entry| entry.id == checked.id) {
            skip(&format!("the mod id {} is already used in this release", code(&checked.id)));
            continue;
        }
        if checked.native && !repo.native {
            skip("it contains DLLs, a maintainer must allow them first");
            found.needs_review = true;
            continue;
        }
        if !repo.mods.contains(&checked.id) {
            repo.mods.push(checked.id.clone());
        }
        found.entries.push(Entry {
            id: checked.id,
            name: checked.name,
            version: checked.version,
            format: checked.format,
            author: author.to_owned(),
            repo: release.repo.clone(),
            tag: release.tag.clone(),
            asset: asset.id,
            url: asset.url.clone(),
            size: asset.size,
            sha256: checked.sha256,
            published: asset.updated.get(..10).unwrap_or_default().to_owned(),
            dependencies: checked.dependencies,
            native: checked.native,
            tags: repo.tags.clone(),
        });
    }

    // A broken release does not take down the previous version, as long as it is online.
    if !found.problems.is_empty() {
        for entry in old {
            let replaced = found.entries.iter().any(|new| new.id == entry.id);
            let allowed = !taken.contains(&entry.id) && (repo.native || !entry.native);
            if !replaced && allowed && source.is_alive(&entry.url)? {
                found.entries.push(entry.clone());
            }
        }
    }
    Ok(found)
}

pub fn entries(db: &Db) -> Result<Vec<Entry>, Error> {
    let index: Index = read_json(&db.root.join("index.json"))?;
    if index.schema != SCHEMA {
        return Err(Error::Internal("index.json: unexpected schema".into()));
    }
    Ok(index.mods)
}

/// Ids that `repo_id` can't use.
pub fn taken(db: &Db, repo_id: u64) -> Result<HashSet<String>, Error> {
    let others = db.repos()?.into_iter().filter(|(id, _)| *id != repo_id);
    let mut taken: HashSet<String> = others.flat_map(|(_, repo)| repo.mods).collect();
    taken.extend(db.moderation()?.blocked_ids);
    Ok(taken)
}

/// Current entries of a repository, whatever its name was at the time.
pub fn entries_of(all: &[Entry], repo: &Repo) -> Vec<Entry> {
    all.iter().filter(|entry| repo.mods.contains(&entry.id)).cloned().collect()
}

/// Reads every repository again and writes the generated files. Returns the problems.
pub fn refresh(db: &Db, source: &dyn Source) -> Result<Vec<String>, Error> {
    let old = entries(db)?;
    let (mut all, mut problems) = (Vec::new(), Vec::new());
    for (id, mut repo) in db.repos()? {
        let before = repo.clone();
        let known = entries_of(&old, &repo);
        match collect(source, id, &mut repo, &taken(db, id)?, &known) {
            Ok(found) => {
                problems.extend(found.problems.iter().map(|p| format!("{}: {p}", repo.repo)));
                all.extend(found.entries);
                if repo != before {
                    db.save(id, &repo)?;
                }
            }
            // GitHub did not answer: nothing changes until next time.
            Err(e) => {
                problems.push(format!("{}: {e}", before.repo));
                all.extend(known);
            }
        }
    }
    write(db, all)?;
    Ok(problems)
}

/// Replaces the entries of one repository.
pub fn replace(db: &Db, repo: &Repo, new: Vec<Entry>) -> Result<(), Error> {
    let mut all = entries(db)?;
    all.retain(|entry| !repo.mods.contains(&entry.id));
    all.extend(new);
    write(db, all)
}

/// Drops the mods whose repository is not listed anymore.
pub fn prune(db: &Db) -> Result<(), Error> {
    let listed: HashSet<String> = db.repos()?.into_values().flat_map(|repo| repo.mods).collect();
    let mut all = entries(db)?;
    all.retain(|entry| listed.contains(&entry.id));
    write(db, all)
}

fn write(db: &Db, entries: Vec<Entry>) -> Result<(), Error> {
    let by_id: BTreeMap<String, Entry> = entries.into_iter().map(|e| (e.id.clone(), e)).collect();
    let mods: Vec<Entry> = by_id.into_values().collect();

    let mut issues = BTreeMap::new();
    for repo in db.repos()?.into_values() {
        for id in repo.mods {
            issues.insert(id, repo.issues.last().copied());
        }
    }
    let mut table =
        String::from("<table>\n<tr><th>Mod</th><th>Author</th><th>Release</th><th></th></tr>\n");
    for entry in &mods {
        let issue = issues.get(&entry.id).copied().flatten();
        table += &row(entry, issue);
    }
    table += "</table>\n";
    if mods.is_empty() {
        table = "No mods yet.\n".into();
    }
    let path = db.root.join("README.md");
    let readme = fs::read_to_string(&path)?;
    let (Some(start), Some(end)) = (readme.find(START), readme.find(END)) else {
        return Err(Error::Internal("README.md: catalog markers missing".into()));
    };
    fs::write(&path, format!("{}{table}{}", &readme[..start + START.len()], &readme[end..]))?;
    write_json(&db.root.join("index.json"), &Index { schema: SCHEMA, mods })
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1_000_000 => format!("{} KB", bytes.div_ceil(1000)),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

/// One line of HTML: Markdown is not interpreted inside.
fn row(entry: &Entry, issue: Option<u64>) -> String {
    let notes: Vec<String> = [entry.native.then(|| "native code".to_owned())]
        .into_iter()
        .flatten()
        .chain(entry.tags.iter().map(|tag| esc(tag)))
        .collect();
    let issue =
        issue.map_or(String::new(), |n| format!(" · <a href=\"../../issues/{n}\">issue</a>"));
    format!(
        "<tr><td><a href=\"https://github.com/{repo}\"><b>{name}</b></a> {version}<br>\
         <sub><code>{id}</code> {notes}</sub></td>\
         <td><a href=\"https://github.com/{author}\">{author}</a></td>\
         <td><a href=\"{url}\">{tag}</a><br><sub>{published}, {size}</sub></td>\
         <td><a href=\"../../issues/new?template=2-report-mod.yml&amp;mod-id={id}\">report</a>\
         {issue}</td></tr>\n",
        repo = esc(&entry.repo),
        name = esc(&entry.name),
        version = esc(&entry.version),
        id = esc(&entry.id),
        notes = notes.join(", "),
        author = esc(&entry.author),
        url = esc(&entry.url),
        tag = esc(&entry.tag),
        published = esc(&entry.published),
        size = size(entry.size),
    )
}

fn esc(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Names come from the author and end up in a Markdown comment.
pub fn code(text: &str) -> String {
    format!("`{}`", plain(text, 80).replace('`', "'"))
}

/// On one line, without control characters, cut at `max`.
pub fn plain(text: &str, max: usize) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(max).collect()
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::db::{Moderation, Submission, User};

    /// Asset id, mod id, native. An empty mod id is an archive that is not a mod.
    type Zip = (u64, &'static str, bool);

    #[derive(Default)]
    struct Fake {
        /// Tag and files, by repository.
        releases: RefCell<BTreeMap<u64, (String, Vec<Zip>)>>,
        downloads: Cell<usize>,
        offline: Cell<bool>,
        dead: Cell<bool>,
    }

    impl Fake {
        fn publish(&self, repo: u64, tag: &str, zips: &[Zip]) {
            self.releases.borrow_mut().insert(repo, (tag.into(), zips.to_vec()));
        }
    }

    impl Source for Fake {
        fn latest(&self, repo_id: u64) -> Result<Option<Release>, String> {
            if self.offline.get() {
                return Err("offline".into());
            }
            Ok(self.releases.borrow().get(&repo_id).map(|(tag, zips)| Release {
                repo: format!("u/r{repo_id}"),
                tag: tag.clone(),
                assets: zips
                    .iter()
                    .map(|(id, name, native)| Asset {
                        id: *id,
                        name: format!("{name}{}.zip", if *native { "+" } else { "" }),
                        size: 1,
                        url: format!("https://github.com/{id}"),
                        updated: "2026-01-02T03:04:05Z".into(),
                    })
                    .collect(),
            }))
        }

        fn check(&self, asset: &Asset) -> Result<Result<Checked, String>, String> {
            self.downloads.set(self.downloads.get() + 1);
            let name = asset.name.trim_end_matches(".zip");
            let id = name.trim_end_matches('+').to_owned();
            if id.is_empty() {
                return Ok(Err("not a mod".into()));
            }
            Ok(Ok(Checked {
                name: format!("<{id}>"),
                version: "1".into(),
                format: 2,
                dependencies: vec![],
                native: name.ends_with('+'),
                sha256: String::new(),
                id,
            }))
        }

        fn is_alive(&self, _: &str) -> Result<bool, String> {
            Ok(!self.dead.get())
        }
    }

    struct Bench {
        db: Db,
        github: Fake,
    }

    impl Bench {
        fn new(test: &str) -> Self {
            let root = std::env::temp_dir().join(format!("moddb-{}-{test}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            let db = Db::new(&root);
            write_json(&root.join("moderation.json"), &Moderation::default()).unwrap();
            write_json(&root.join("index.json"), &Index { schema: 1, mods: vec![] }).unwrap();
            fs::write(root.join("README.md"), format!("top\n{START}{END}\nend")).unwrap();
            Self { db, github: Fake::default() }
        }

        /// Lists a repository without looking at its release.
        fn add(&self, repo_id: u64, user: u64, trusted: bool) -> Result<(), Error> {
            let submission = Submission {
                repo_id,
                repo: format!("u/r{repo_id}"),
                submitter: User { login: "u".into(), id: user },
                tags: vec!["track".into()],
                issue: Some(repo_id * 10),
                date: "2026-01-01".into(),
                trusted,
            };
            self.db.save(repo_id, &self.db.register(&submission)?)
        }

        /// `id@tag` of each published mod, and the number of problems.
        fn refresh(&self) -> (Vec<String>, usize) {
            let problems = refresh(&self.db, &self.github).unwrap().len();
            let all = entries(&self.db).unwrap();
            (all.iter().map(|e| format!("{}@{}", e.id, e.tag)).collect(), problems)
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.db.root);
        }
    }

    fn list(mods: &[&str], problems: usize) -> (Vec<String>, usize) {
        (mods.iter().map(|m| m.to_string()).collect(), problems)
    }

    #[test]
    fn follows_releases_without_downloading_twice() {
        let b = Bench::new("follow");
        b.add(1, 1, false).unwrap();
        b.github.publish(1, "v1", &[(1, "a", false), (2, "b", false)]);
        assert_eq!(b.refresh(), list(&["a@v1", "b@v1"], 0));
        assert_eq!(b.refresh(), list(&["a@v1", "b@v1"], 0));
        assert_eq!(b.github.downloads.get(), 2);
        // A new release, where one of the mods is gone.
        b.github.publish(1, "v2", &[(3, "a", false)]);
        assert_eq!(b.refresh(), list(&["a@v2"], 0));

        let readme = fs::read_to_string(b.db.root.join("README.md")).unwrap();
        assert!(readme.starts_with("top\n") && readme.ends_with("\nend"));
        assert!(readme.contains("<b>&lt;a&gt;</b>") && readme.contains("issues/10\""));
    }

    #[test]
    fn a_bad_release_keeps_the_previous_version() {
        let b = Bench::new("bad");
        b.add(1, 1, false).unwrap();
        b.github.publish(1, "v1", &[(1, "a", false)]);
        b.refresh();
        b.github.publish(1, "v2", &[(2, "", false)]);
        assert_eq!(b.refresh(), list(&["a@v1"], 1));
        b.github.offline.set(true);
        assert_eq!(b.refresh(), list(&["a@v1"], 1));
        b.github.offline.set(false);
        // Nothing to link to anymore.
        b.github.dead.set(true);
        assert_eq!(b.refresh(), list(&[], 1));
    }

    #[test]
    fn native_code_waits_for_a_maintainer() {
        let b = Bench::new("native");
        b.add(1, 1, false).unwrap();
        b.github.publish(1, "v1", &[(1, "a", false)]);
        b.refresh();
        b.github.publish(1, "v2", &[(2, "a", true)]);
        assert_eq!(b.refresh(), list(&["a@v1"], 1));
        b.add(1, 9, true).unwrap();
        assert_eq!(b.refresh(), list(&["a@v2"], 0));
        // Allowed once, its updates go through.
        b.add(1, 1, false).unwrap();
        b.github.publish(1, "v3", &[(3, "a", true)]);
        assert_eq!(b.refresh(), list(&["a@v3"], 0));
    }

    #[test]
    fn ids_belong_to_the_first_repository() {
        let b = Bench::new("ids");
        b.add(2, 2, false).unwrap();
        b.github.publish(2, "v1", &[(1, "a", false)]);
        b.refresh();
        // Even with a smaller repository id, and even once the mod is withdrawn.
        b.add(1, 1, false).unwrap();
        b.github.publish(1, "evil", &[(5, "a", false)]);
        assert_eq!(b.refresh(), list(&["a@v1"], 1));
        b.github.publish(2, "v2", &[(6, "b", false)]);
        assert_eq!(b.refresh(), list(&["b@v2"], 1));
    }

    #[test]
    fn moderation() {
        let b = Bench::new("moderation");
        for repo in 1..=3 {
            b.add(repo, 1, false).unwrap();
        }
        assert!(matches!(b.add(4, 1, false), Err(Error::Rejected(_))), "daily limit");
        b.add(5, 2, false).unwrap();
        b.github.publish(1, "v1", &[(1, "a", false)]);
        b.github.publish(2, "v1", &[(2, "b", false)]);
        b.github.publish(5, "v1", &[(3, "c", false)]);
        b.refresh();

        assert_eq!(b.db.remove(10, None).unwrap(), ["u/r1"]);
        prune(&b.db).unwrap();
        assert_eq!(b.refresh().0, ["b@v1", "c@v1"]);
        assert!(matches!(b.add(1, 1, false), Err(Error::Rejected(_))), "blocked repository");
        b.github.publish(5, "v2", &[(3, "c", false), (4, "a", false)]);
        assert_eq!(b.refresh(), list(&["b@v1", "c@v2"], 2), "blocked id");

        // A ban takes everything from its user, even from an unrelated issue.
        let user = User { login: "u".into(), id: 1 };
        assert_eq!(b.db.remove(999, Some(&user)).unwrap().len(), 2);
        assert_eq!(b.refresh().0, ["c@v2"]);
        assert!(matches!(b.add(7, 1, false), Err(Error::Rejected(_))), "banned");
    }
}
