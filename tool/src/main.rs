// Same files as in Trophy Loader, which uses more of them.
#[allow(dead_code)]
mod archive;
mod bot;
mod catalog;
mod db;
mod github;
mod i18n;
mod library;
#[allow(dead_code)]
mod manifest;

use std::process::ExitCode;

use db::{Db, Error, Submission, User};
use github::GitHub;

const USAGE: &str = "usage (from the root of the repository):
  moddb check                               check the stored files
  moddb add <owner/name> <YYYY-MM-DD> [tag…]  list a repository by hand, DLLs allowed
  moddb refresh                             follow the releases, update index.json and README.md
In GitHub Actions: submit, moderate, sync";

/// Lists a repository on behalf of its owner.
fn add(db: &Db, repo: &str, date: &str, tags: &[&str]) -> Result<(), String> {
    let gh = GitHub::local();
    let name = bot::repo_name(repo, &gh.server).ok_or("bad repository name")?;
    if let Some(tag) = tags.iter().find(|tag| !bot::TAGS.contains(tag)) {
        return Err(format!("unknown tag {tag}, choose among {}", bot::TAGS.join(", ")));
    }
    let found = gh.get(&format!("/repos/{name}"))?;
    let (Some(repo_id), Some(owner), Some(login)) =
        (found["id"].as_u64(), found["owner"]["id"].as_u64(), found["owner"]["login"].as_str())
    else {
        return Err("unexpected answer from GitHub".into());
    };
    let submission = Submission {
        repo_id,
        repo: name,
        submitter: User { login: login.into(), id: owner },
        tags: tags.iter().map(|tag| tag.to_string()).collect(),
        issue: None,
        date: date.into(),
        trusted: true,
    };
    let repo = db.register(&submission).map_err(Error::text)?;
    db.save(repo_id, &repo).map_err(Error::text)
}

fn run(args: &[&str]) -> Result<(), String> {
    let db = Db::new(".");
    match args {
        ["check"] => {
            let repos = db.repos().map_err(Error::text)?;
            db.moderation().map_err(Error::text)?;
            let mods = catalog::entries(&db).map_err(Error::text)?;
            println!("{} repositories, {} mods", repos.len(), mods.len());
            Ok(())
        }
        ["add", repo, date, tags @ ..] => add(&db, repo, date, tags),
        ["refresh"] => {
            for problem in catalog::refresh(&db, &GitHub::local()).map_err(Error::text)? {
                eprintln!("warning: {problem}");
            }
            run(&["check"])
        }
        ["submit"] => bot::submit(&db),
        ["moderate"] => bot::moderate(&db),
        ["sync"] => bot::sync(&db),
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
