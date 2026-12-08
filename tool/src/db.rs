//! The database: `repos/<repository id>.json` and `moderation.json`.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde::{de::DeserializeOwned, Deserialize, Serialize};

pub const MAX_NEW_PER_DAY: usize = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub login: String,
    /// Logins can change hands, ids cannot.
    pub id: u64,
}

/// A listed repository. Its file is named after its id, which survives renames.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Repo {
    /// `owner/name`, updated when the repository moves.
    pub repo: String,
    pub submitter: User,
    /// Mod ids that belong to this repository, first come, first served.
    pub mods: Vec<String>,
    /// A maintainer allowed this repository to publish DLLs.
    pub native: bool,
    pub tags: Vec<String>,
    /// Issues that listed this repository, oldest first.
    pub issues: Vec<u64>,
    /// `YYYY-MM-DD`
    pub added: String,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Moderation {
    pub blocked_repos: Vec<u64>,
    pub blocked_ids: Vec<String>,
    pub banned_users: Vec<User>,
}

pub struct Submission {
    pub repo_id: u64,
    pub repo: String,
    pub submitter: User,
    pub tags: Vec<String>,
    pub issue: Option<u64>,
    pub date: String,
    /// Maintainers skip the daily limit and the review of native code.
    pub trusted: bool,
}

#[derive(Debug)]
pub enum Error {
    /// Shown to the submitter.
    Rejected(String),
    /// Our problem, not theirs.
    Internal(String),
}

impl Error {
    pub fn text(self) -> String {
        match self {
            Self::Rejected(text) | Self::Internal(text) => text,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Internal(e.to_string())
    }
}

pub struct Db {
    pub root: PathBuf,
}

impl Db {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn path(&self, id: u64) -> PathBuf {
        self.root.join("repos").join(format!("{id}.json"))
    }

    pub fn repos(&self) -> Result<BTreeMap<u64, Repo>, Error> {
        let mut repos = BTreeMap::new();
        // Git does not keep empty folders.
        fs::create_dir_all(self.root.join("repos"))?;
        for file in fs::read_dir(self.root.join("repos"))? {
            let path = file?.path();
            let id = path.file_stem().and_then(|name| name.to_str()?.parse().ok());
            let id = id.filter(|id| path == self.path(*id));
            let id = id.ok_or_else(|| Error::Internal(format!("unexpected {}", path.display())))?;
            repos.insert(id, read_json(&path)?);
        }
        Ok(repos)
    }

    pub fn save(&self, id: u64, repo: &Repo) -> Result<(), Error> {
        write_json(&self.path(id), repo)
    }

    pub fn moderation(&self) -> Result<Moderation, Error> {
        read_json(&self.root.join("moderation.json"))
    }

    /// The repository as it would be listed, if its submitter is allowed to. Not saved.
    pub fn register(&self, s: &Submission) -> Result<Repo, Error> {
        let reject = |why: &str| Err(Error::Rejected(why.into()));
        let moderation = self.moderation()?;
        if moderation.banned_users.iter().any(|user| user.id == s.submitter.id) {
            return reject("this account can no longer list mods");
        }
        if moderation.blocked_repos.contains(&s.repo_id) {
            return reject("this repository was delisted by a maintainer");
        }
        let repos = self.repos()?;
        let mut repo = match repos.get(&s.repo_id) {
            Some(known) => known.clone(),
            None => {
                let today = repos
                    .values()
                    .filter(|repo| repo.submitter.id == s.submitter.id && repo.added == s.date);
                if !s.trusted && today.count() >= MAX_NEW_PER_DAY {
                    return Err(Error::Rejected(format!(
                        "limit of {MAX_NEW_PER_DAY} new repositories per day reached: \
                         edit this issue tomorrow to try again"
                    )));
                }
                Repo {
                    repo: String::new(),
                    submitter: s.submitter.clone(),
                    mods: vec![],
                    native: false,
                    tags: vec![],
                    issues: vec![],
                    added: s.date.clone(),
                }
            }
        };
        repo.repo = s.repo.clone();
        repo.tags = s.tags.clone();
        repo.native |= s.trusted;
        if let Some(issue) = s.issue.filter(|issue| !repo.issues.contains(issue)) {
            repo.issues.push(issue);
        }
        Ok(repo)
    }

    /// Delists the repositories submitted by an issue and blocks them. A ban delists
    /// everything from its user: their next releases would be published on their own.
    pub fn remove(&self, issue: u64, ban: Option<&User>) -> Result<Vec<String>, Error> {
        let mut moderation = self.moderation()?;
        let mut removed = Vec::new();
        for (id, repo) in self.repos()? {
            let banned = ban.is_some_and(|user| user.id == repo.submitter.id);
            if banned || repo.issues.contains(&issue) {
                fs::remove_file(self.path(id))?;
                moderation.blocked_repos.push(id);
                moderation.blocked_ids.extend(repo.mods);
                removed.push(repo.repo);
            }
        }
        if let Some(user) = ban {
            if !moderation.banned_users.iter().any(|banned| banned.id == user.id) {
                moderation.banned_users.push(user.clone());
            }
        }
        write_json(&self.root.join("moderation.json"), &moderation)?;
        Ok(removed)
    }
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, Error> {
    let bad = |e: String| Error::Internal(format!("{}: {e}", path.display()));
    let text = fs::read(path).map_err(|e| bad(e.to_string()))?;
    serde_json::from_slice(&text).map_err(|e| bad(e.to_string()))
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    let text = serde_json::to_string_pretty(value).map_err(|e| Error::Internal(e.to_string()))?;
    Ok(fs::write(path, text + "\n")?)
}
