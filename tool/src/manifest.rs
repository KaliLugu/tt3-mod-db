//! `mod.toml`, formats 1 et 2. Le contrat est `docs/format-mod.md` du dépôt tt3-decomp.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::i18n::{fill, tx};

/// Version du contrat la plus récente que gère ce programme.
pub const FORMAT: i64 = 2;

const FORMAT_1_KEYS: [&str; 9] = [
    "format",
    "id",
    "nom",
    "version",
    "auteurs",
    "description",
    "teste_en_jeu",
    "dependances",
    "incompatibles",
];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: i64,
    pub id: String,
    #[serde(rename = "nom")]
    pub name: String,
    pub version: String,
    #[serde(rename = "auteurs", default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "icone")]
    pub icon: Option<String>,
    #[serde(rename = "banniere")]
    pub banner: Option<String>,
    #[serde(rename = "teste_en_jeu", default = "yes")]
    pub tested: bool,
    #[serde(rename = "dependances", default)]
    pub dependencies: Vec<Dependency>,
    #[serde(rename = "incompatibles", default)]
    pub conflicts: Vec<String>,
    #[serde(rename = "apres", default)]
    pub after: Vec<String>,
    /// Ne concerne que le modloader : les fichiers s'installent quel que soit le build.
    #[allow(dead_code)]
    #[serde(rename = "jeu", default)]
    game: GameBuilds,
    pub dll: Option<Dlls>,
    #[serde(default)]
    pub options: BTreeMap<String, ModOption>,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Dependency {
    Id(String),
    Versioned(VersionedDependency),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionedDependency {
    id: String,
    version_min: Option<String>,
}

impl Dependency {
    pub fn id(&self) -> &str {
        match self {
            Self::Id(id) => id,
            Self::Versioned(dependency) => &dependency.id,
        }
    }

    pub fn version_min(&self) -> Option<&str> {
        match self {
            Self::Id(_) => None,
            Self::Versioned(dependency) => dependency.version_min.as_deref(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct GameBuilds {
    #[allow(dead_code)]
    #[serde(default)]
    builds: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dlls {
    #[serde(rename = "ajoutees", default)]
    pub added: Vec<Dll>,
    #[serde(rename = "modifiees", default)]
    pub patched: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dll {
    #[serde(rename = "fichier")]
    pub file: String,
    // Pour le modloader.
    #[allow(dead_code)]
    #[serde(default)]
    proxy_ancien: bool,
    #[allow(dead_code)]
    #[serde(default = "yes")]
    au_demarrage: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Kind {
    #[serde(rename = "booleen")]
    Bool,
    #[serde(rename = "entier")]
    Int,
    #[serde(rename = "reel")]
    Real,
    #[serde(rename = "texte")]
    Text,
    #[serde(rename = "touche")]
    Key,
    #[serde(rename = "choix")]
    Choice,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModOption {
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(rename = "defaut")]
    pub default: OptionValue,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "valeurs", default)]
    pub choices: Vec<String>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptionValue {
    Bool(bool),
    Int(i64),
    Real(f64),
    Text(String),
}

pub type OptionValues = BTreeMap<String, OptionValue>;

impl ModOption {
    /// La valeur, ramenée au type de l'option, ou `None` si elle n'est pas permise.
    pub fn accept(&self, value: &OptionValue) -> Option<OptionValue> {
        let in_range =
            |n: f64| self.min.is_none_or(|min| n >= min) && self.max.is_none_or(|max| n <= max);
        let ok = match (self.kind, value) {
            (Kind::Real, OptionValue::Int(n)) => return self.accept(&OptionValue::Real(*n as f64)),
            (Kind::Bool, OptionValue::Bool(_)) | (Kind::Text, OptionValue::Text(_)) => true,
            (Kind::Int, OptionValue::Int(n)) => in_range(*n as f64),
            (Kind::Real, OptionValue::Real(n)) => n.is_finite() && in_range(*n),
            (Kind::Key, OptionValue::Text(key)) => key_code(key).is_some(),
            (Kind::Choice, OptionValue::Text(choice)) => self.choices.contains(choice),
            _ => false,
        };
        ok.then(|| value.clone())
    }
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
        let format = table.get("format").and_then(toml::Value::as_integer).unwrap_or(0);
        if format > FORMAT {
            return Err(fill(tx().err_format, &[("format", &format.to_string())]));
        }
        // Le format 1 ignore les clés qu'il ne connaît pas, le format 2 les refuse.
        if format == 1 {
            table.retain(|key, _| FORMAT_1_KEYS.contains(&key));
        }
        let mut manifest: Self =
            table.try_into().map_err(|e: toml::de::Error| e.message().to_owned())?;
        manifest.validate()?;
        Ok(manifest)
    }

    fn validate(&mut self) -> Result<(), String> {
        let bad = |key: &str| Err(fill(tx().err_value, &[("key", key)]));
        let name_ok = |name: &str, extra: &[u8]| {
            let allowed =
                |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || extra.contains(&b);
            !name.is_empty() && name.bytes().all(allowed)
        };
        if self.format < 1 {
            return bad("format");
        }
        if !name_ok(&self.id, b"_-") {
            return bad("id");
        }
        if self.name.trim().is_empty() {
            return bad("nom");
        }
        if self.format >= 2 {
            if self.description.trim().is_empty() {
                return bad("description");
            }
            if self.dll.is_none() {
                return bad("[dll]");
            }
        }
        for (name, option) in &mut self.options {
            match option.accept(&option.default) {
                Some(default) if name_ok(name, b"_") => option.default = default,
                _ => return bad(&format!("options.{name}")),
            }
        }
        Ok(())
    }

    /// Les valeurs de toutes les options : celles de l'utilisateur, sinon celles par défaut.
    pub fn values(&self, chosen: &OptionValues) -> OptionValues {
        self.options
            .iter()
            .map(|(name, option)| {
                let value = chosen.get(name).and_then(|value| option.accept(value));
                (name.clone(), value.unwrap_or_else(|| option.default.clone()))
            })
            .collect()
    }
}

/// Code virtuel Windows d'une touche : lettre, chiffre, `F1` à `F24`, ou code (`0x2D`).
pub fn key_code(key: &str) -> Option<i64> {
    let key = key.to_ascii_uppercase();
    if let Some(hex) = key.strip_prefix("0X") {
        return i64::from_str_radix(hex, 16).ok().filter(|code| (1..=0xfe).contains(code));
    }
    match key.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => Some(i64::from(*c)),
        [b'F', number @ ..] if number.iter().all(u8::is_ascii_digit) => {
            key[1..].parse().ok().filter(|n| (1..=24).contains(n)).map(|n: i64| 0x6f + n)
        }
        _ => None,
    }
}

/// Comparaison numérique champ par champ : « 1.10 » vient après « 1.9 ».
pub fn version_at_least(version: &str, min: &str) -> bool {
    let fields = |text: &str| -> Vec<u64> {
        let mut fields: Vec<u64> = text
            .split(|c: char| !c.is_ascii_digit())
            .filter(|field| !field.is_empty())
            .map(|field| field.parse().unwrap_or(u64::MAX))
            .collect();
        while fields.last() == Some(&0) {
            fields.pop();
        }
        fields
    };
    fields(version) >= fields(min)
}

#[cfg(test)]
mod tests {
    use super::*;

    const V2: &str = "format = 2\nid = \"a\"\nnom = \"A\"\nversion = \"1\"\ndescription = \"d\"\n";

    #[test]
    fn format_2_is_strict_and_format_1_is_not() {
        let v1 = "format = 1\nid = \"a-1\"\nnom = \"A\"\nversion = \"1\"\ninconnue = 3\n";
        assert!(Manifest::parse(v1).is_ok());
        assert!(Manifest::parse(&format!("{V2}[dll]\n")).is_ok());
        assert!(Manifest::parse(V2).is_err(), "[dll] est obligatoire");
        assert!(Manifest::parse(&format!("{V2}inconnue = 3\n[dll]\n")).is_err());
        assert!(Manifest::parse(&format!("{V2}[dll]\n").replace("\"a\"", "\"A b\"")).is_err());
        let newer = Manifest::parse("format = 3\nnouveau = 1").unwrap_err();
        assert!(newer.contains('3'), "{newer}");
    }

    #[test]
    fn dependencies_can_ask_for_a_version() {
        let text =
            format!("{V2}dependances = [\"b\", {{ id = \"c\", version_min = \"22\" }}]\n[dll]");
        let manifest = Manifest::parse(&text).unwrap();
        let found: Vec<_> =
            manifest.dependencies.iter().map(|d| (d.id(), d.version_min())).collect();
        assert_eq!(found, [("b", None), ("c", Some("22"))]);
        assert!(version_at_least("1.10", "1.9") && version_at_least("2", "2.0"));
        assert!(!version_at_least("21", "22"));
    }

    #[test]
    fn options_are_typed_and_bounded() {
        let option = "[options.x]\ntype = \"reel\"\nmin = 1\nmax = 50\ndefaut = ";
        let manifest = Manifest::parse(&format!("{V2}[dll]\n{option}40")).unwrap();
        assert_eq!(manifest.options["x"].default, OptionValue::Real(40.0));
        assert!(Manifest::parse(&format!("{V2}[dll]\n{option}60")).is_err());

        let chosen = |value| manifest.values(&[("x".to_owned(), value)].into())["x"].clone();
        assert_eq!(chosen(OptionValue::Int(2)), OptionValue::Real(2.0));
        assert_eq!(chosen(OptionValue::Real(99.0)), OptionValue::Real(40.0));
    }

    #[test]
    fn keys_become_virtual_codes() {
        let codes = ["V", "v", "7", "F1", "F24", "0x2D"].map(key_code);
        assert_eq!(codes, [0x56, 0x56, 0x37, 0x70, 0x87, 0x2d].map(Some));
        assert_eq!(["", "F0", "F25", "AB", "0x", "é"].map(key_code), [None; 6]);
    }
}
