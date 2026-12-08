//! GitHub API and git, as used inside GitHub Actions.

use std::{
    cell::RefCell,
    collections::HashMap,
    env,
    fs::{self, File},
    io::{Read, Write},
    process::{Command, Stdio},
    time::Duration,
};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{
    archive,
    catalog::{plain, Asset, Checked, Need, Release, Source},
};

/// GitHub's own limit for a release file.
const MAX_ZIP: u64 = 2 << 30;
const MAX_ID: usize = 64;

pub type Res<T> = Result<T, String>;

pub fn var(name: &str) -> Res<String> {
    env::var(name).map_err(|_| format!("{name} is not set"))
}

pub struct GitHub {
    agent: ureq::Agent,
    api: String,
    pub server: String,
    pub repo: String,
    pub branch: String,
    /// Only optional on someone's machine.
    token: Option<String>,
    /// Archives checked so far: a commit may have to start over.
    checked: RefCell<HashMap<u64, Result<Checked, String>>>,
}

impl GitHub {
    pub fn from_env() -> Res<GitHub> {
        // The bot resets the working tree: never do that on someone's machine.
        if var("GITHUB_ACTIONS")? != "true" {
            return Err("this command only runs in GitHub Actions".into());
        }
        Ok(Self {
            api: var("GITHUB_API_URL")?,
            server: var("GITHUB_SERVER_URL")?,
            repo: var("GITHUB_REPOSITORY")?,
            branch: var("DEFAULT_BRANCH")?,
            token: Some(var("GITHUB_TOKEN")?),
            ..Self::local()
        })
    }

    /// To read public repositories from anywhere.
    pub fn local() -> Self {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .user_agent("tt3-mod-db")
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .timeout_recv_body(Some(Duration::from_secs(1200)))
            .build()
            .into();
        Self {
            agent,
            api: "https://api.github.com".into(),
            server: "https://github.com".into(),
            repo: String::new(),
            branch: String::new(),
            token: env::var("GITHUB_TOKEN").ok(),
            checked: RefCell::default(),
        }
    }

    /// Returns the HTTP status and the JSON body (`null` if empty).
    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Res<(u16, Value)> {
        let mut req = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.api))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(token) = &self.token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        let err = |e: String| format!("{method} {path}: {e}");
        let res = match body {
            Some(b) => self.agent.run(
                req.header("Content-Type", "application/json")
                    .body(b.to_string())
                    .map_err(|e| err(e.to_string()))?,
            ),
            None => self.agent.run(req.body(()).map_err(|e| err(e.to_string()))?),
        };
        let mut res = res.map_err(|e| err(e.to_string()))?;
        let text = res.body_mut().read_to_string().map_err(|e| err(e.to_string()))?;
        Ok((res.status().as_u16(), serde_json::from_str(&text).unwrap_or(Value::Null)))
    }

    fn ok(&self, method: &str, path: &str, body: Option<Value>) -> Res<Value> {
        match self.call(method, path, body)? {
            (200..=299, v) => Ok(v),
            (s, v) => Err(format!("{method} {path}: HTTP {s} {}", v["message"])),
        }
    }

    pub fn get(&self, path: &str) -> Res<Value> {
        self.ok("GET", path, None)
    }

    /// `None` if it does not exist, is private or was taken down.
    pub fn find(&self, path: &str) -> Res<Option<Value>> {
        match self.call("GET", path, None)? {
            (200..=299, v) => Ok(Some(v)),
            (404 | 451, _) => Ok(None),
            (403, v) if v["block"].is_object() => Ok(None),
            (s, v) => Err(format!("GET {path}: HTTP {s} {}", v["message"])),
        }
    }

    pub fn repo_get(&self, path: &str) -> Res<Value> {
        self.get(&format!("/repos/{}{path}", self.repo))
    }

    pub fn comment(&self, issue: u64, body: &str) -> Res<()> {
        let path = format!("/repos/{}/issues/{issue}/comments", self.repo);
        self.ok("POST", &path, Some(json!({ "body": body })))?;
        Ok(())
    }

    pub fn close(&self, issue: u64, reason: &str) -> Res<()> {
        let path = format!("/repos/{}/issues/{issue}", self.repo);
        let body = json!({ "state": "closed", "state_reason": reason });
        self.ok("PATCH", &path, Some(body))?;
        Ok(())
    }

    /// Creates a label unless it exists.
    pub fn ensure_label(&self, name: &str, color: &str, description: &str) -> Res<()> {
        let path = format!("/repos/{}/labels", self.repo);
        let body = json!({ "name": name, "color": color, "description": description });
        match self.call("POST", &path, Some(body))? {
            (200..=299 | 422, _) => Ok(()),
            (s, v) => Err(format!("POST {path}: HTTP {s} {}", v["message"])),
        }
    }

    /// Opens a pull request; an already open one is fine.
    pub fn pull_request(&self, head: &str, title: &str, body: &str) -> Res<()> {
        let owner = self.repo.split('/').next().unwrap_or("");
        let open = self.repo_get(&format!("/pulls?state=open&head={owner}:{head}"))?;
        if open.as_array().is_some_and(|a| !a.is_empty()) {
            return Ok(());
        }
        let path = format!("/repos/{}/pulls", self.repo);
        let pr = json!({ "title": title, "body": body, "head": head, "base": self.branch });
        self.ok("POST", &path, Some(pr))?;
        Ok(())
    }

    /// Downloads to a file, without sending the token, and returns its SHA-256.
    fn download(&self, asset: &Asset, file: &mut File) -> Res<String> {
        let err = |e: String| format!("{}: {e}", asset.url);
        let mut res = self.agent.get(&asset.url).call().map_err(|e| err(e.to_string()))?;
        if res.status() != 200 {
            return Err(err(format!("HTTP {}", res.status())));
        }
        let mut body = res.body_mut().as_reader().take(asset.size + 1);
        let (mut hash, mut size, mut buffer) = (Sha256::new(), 0, vec![0; 64 << 10]);
        loop {
            let n = body.read(&mut buffer).map_err(|e| err(e.to_string()))?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
            file.write_all(&buffer[..n]).map_err(|e| err(e.to_string()))?;
            size += n as u64;
        }
        if size != asset.size {
            return Err(err("unexpected size".into()));
        }
        Ok(hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
    }

    pub fn git(&self, args: &[&str]) -> Res<()> {
        print!("{}", self.git_out(args, "")?);
        Ok(())
    }

    /// Runs git and returns its output. The token goes through the environment,
    /// so it is neither on disk nor in the process list.
    pub fn git_out(&self, args: &[&str], stdin: &str) -> Res<String> {
        let auth =
            base64(format!("x-access-token:{}", self.token.as_deref().unwrap_or("")).as_bytes());
        let bot = "github-actions[bot]";
        let mail = "41898282+github-actions[bot]@users.noreply.github.com";
        let fail = |e: std::io::Error| format!("git: {e}");
        let mut child = Command::new("git")
            .args(args)
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", format!("http.{}/.extraheader", self.server))
            .env("GIT_CONFIG_VALUE_0", format!("Authorization: Basic {auth}"))
            .env("GIT_AUTHOR_NAME", bot)
            .env("GIT_AUTHOR_EMAIL", mail)
            .env("GIT_COMMITTER_NAME", bot)
            .env("GIT_COMMITTER_EMAIL", mail)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(fail)?;
        // Closed right away. Git may not read it at all: ignore that.
        if let Some(mut pipe) = child.stdin.take() {
            let _ = pipe.write_all(stdin.as_bytes());
        }
        let out = child.wait_with_output().map_err(fail)?;
        if !out.status.success() {
            return Err(format!("git {} failed", args.join(" ")));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

impl Source for GitHub {
    fn latest(&self, repo_id: u64) -> Res<Option<Release>> {
        // By id: a repository keeps it when renamed, and nobody else can get it.
        let Some(repo) = self.find(&format!("/repositories/{repo_id}"))? else { return Ok(None) };
        let path = format!("/repositories/{repo_id}/releases/latest");
        let Some(release) = self.find(&path)? else { return Ok(None) };
        let text = |v: &Value, key: &str| {
            v[key].as_str().map(str::to_owned).ok_or(format!("{path}: `{key}` missing"))
        };
        let number =
            |v: &Value, key: &str| v[key].as_u64().ok_or(format!("{path}: `{key}` missing"));
        let mut assets = Vec::new();
        for asset in release["assets"].as_array().into_iter().flatten() {
            assets.push(Asset {
                id: number(asset, "id")?,
                name: text(asset, "name")?,
                size: number(asset, "size")?,
                url: text(asset, "browser_download_url")?,
                updated: text(asset, "updated_at")?,
            });
        }
        Ok(Some(Release {
            repo: text(&repo, "full_name")?,
            tag: text(&release, "tag_name")?,
            assets,
        }))
    }

    fn check(&self, asset: &Asset) -> Res<Result<Checked, String>> {
        if let Some(checked) = self.checked.borrow().get(&asset.id) {
            return Ok(checked.clone());
        }
        if asset.size > MAX_ZIP {
            return Ok(Err("too big".into()));
        }
        let path = env::temp_dir().join(format!("moddb-{}-{}.zip", std::process::id(), asset.id));
        let mut file = File::create(&path).map_err(|e| e.to_string())?;
        let checked = self.download(asset, &mut file).map(|sha256| inspect(&path, sha256));
        // Only the link is kept.
        let _ = fs::remove_file(&path);
        let checked = checked?;
        self.checked.borrow_mut().insert(asset.id, checked.clone());
        Ok(checked)
    }

    fn is_alive(&self, url: &str) -> Res<bool> {
        let res = self.agent.get(url).header("Range", "bytes=0-0").call();
        match res.map_err(|e| format!("{url}: {e}"))?.status().as_u16() {
            200..=299 => Ok(true),
            404 | 410 | 451 => Ok(false),
            s => Err(format!("{url}: HTTP {s}")),
        }
    }
}

fn inspect(path: &std::path::Path, sha256: String) -> Result<Checked, String> {
    let manifest = archive::Archive::open(path).map_err(|e| plain(&e, 300))?.manifest;
    if manifest.id.len() > MAX_ID {
        return Err(format!("the mod id is too long ({MAX_ID} characters max)"));
    }
    let dependencies = manifest.dependencies.iter().map(|dependency| Need {
        id: plain(dependency.id(), MAX_ID),
        version_min: dependency.version_min().map(|min| plain(min, 30)),
    });
    Ok(Checked {
        id: manifest.id.clone(),
        name: plain(&manifest.name, 60),
        version: plain(&manifest.version, 30),
        format: manifest.format,
        dependencies: dependencies.take(50).collect(),
        native: manifest.dll.as_ref().is_some_and(|dll| !dll.added.is_empty()),
        sha256,
    })
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64() {
        for (a, b) in [("a", "YQ=="), ("ab", "YWI="), ("abc", "YWJj"), ("", "")] {
            assert_eq!(super::base64(a.as_bytes()), b);
        }
    }
}
