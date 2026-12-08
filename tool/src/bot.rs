//! What happens on GitHub: submissions, moderation and regular updates.

use std::{thread::sleep, time::Duration};

use serde_json::Value;

use crate::{
    catalog::{self, code, Found},
    db::{Db, Error, Repo, Submission, User},
    github::{var, GitHub, Res},
};

const MIN_ACCOUNT_DAYS: i64 = 30;
const MAX_ISSUES_PER_DAY: usize = 10;

const LABELS: [(&str, &str, &str); 4] = [
    ("mod", "1d76db", "Mod submission"),
    ("report", "d93f0b", "Problem with a listed mod"),
    ("remove", "b60205", "Maintainers: delist this repository"),
    ("ban", "000000", "Maintainers: delist everything from this author and block them"),
];
pub const TAGS: [&str; 10] = [
    "track",
    "bike",
    "livery",
    "rider",
    "physics",
    "graphics",
    "sound",
    "interface",
    "gameplay",
    "tool",
];

#[derive(Debug, PartialEq)]
struct Form {
    /// `owner/name`
    repo: String,
    tags: Vec<String>,
}

/// Answer below a `### title` heading of an issue form.
fn section<'a>(body: &'a str, title: &str) -> &'a str {
    let mut start = None;
    let mut pos = 0;
    for line in body.split_inclusive('\n') {
        if let Some(h) = line.strip_prefix("### ") {
            if let Some(s) = start {
                return body[s..pos].trim();
            }
            if h.trim() == title {
                start = Some(pos + line.len());
            }
        }
        pos += line.len();
    }
    start.map_or("", |s| body[s..].trim())
}

/// `owner/name` from a link to a repository, or from `owner/name` itself.
pub fn repo_name(text: &str, server: &str) -> Option<String> {
    let text = text.trim();
    let path = text.strip_prefix(server).and_then(|rest| rest.strip_prefix('/')).unwrap_or(text);
    let mut parts = path.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let name = name.strip_suffix(".git").unwrap_or(name);
    let ok = |part: &str| {
        !part.is_empty()
            && !part.starts_with('.')
            && part.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    };
    (ok(owner) && ok(name)).then(|| format!("{owner}/{name}"))
}

fn parse_form(body: &str, server: &str) -> Result<Form, String> {
    let body = &body.replace("\r\n", "\n");
    let agreement = section(body, "Agreement");
    if !agreement.to_lowercase().contains("- [x]") || agreement.contains("- [ ]") {
        return Err("the agreement box must be checked".into());
    }
    let repo = repo_name(section(body, "Repository"), server)
        .ok_or(format!("the repository must look like `{server}/you/your-mod`"))?;
    let tags = section(body, "Tags").split(',').map(str::trim);
    let tags = tags.filter(|tag| TAGS.contains(tag)).map(str::to_owned).collect();
    Ok(Form { repo, tags })
}

/// Days since 1970-01-01 of a `YYYY-MM-DD…` date.
fn days(date: &str) -> Option<i64> {
    let mut it = date.get(..10)?.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (it.next()??, it.next()??, it.next()??);
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    Some(y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + d - 1 - 719_468)
}

fn text<'a>(v: &'a Value, key: &str) -> Res<&'a str> {
    v[key].as_str().ok_or(format!("`{key}` missing"))
}

fn has_label(issue: &Value, name: &str) -> bool {
    issue["labels"].as_array().is_some_and(|a| a.iter().any(|l| l["name"] == name))
}

fn user(issue: &Value) -> Res<User> {
    Ok(User {
        login: text(&issue["user"], "login")?.to_string(),
        id: issue["user"]["id"].as_u64().ok_or("user id missing")?,
    })
}

fn issue_number() -> Res<u64> {
    var("ISSUE_NUMBER")?.parse().map_err(|_| "bad ISSUE_NUMBER".into())
}

/// Applies `change` on top of the latest commit and pushes it, starting over if
/// someone else pushed meanwhile. `change` returns the commit message, or
/// `None` if there is nothing to do.
fn commit<T>(
    gh: &GitHub,
    target: &str,
    mut change: impl FnMut() -> Result<(Option<String>, T), Error>,
) -> Result<T, Error> {
    let git = |args: &[&str]| gh.git(args).map_err(Error::Internal);
    let mut tries = 0;
    loop {
        git(&["fetch", "--depth=1", "origin", &gh.branch])?;
        git(&["reset", "--hard", "FETCH_HEAD"])?;
        let (message, out) = change()?;
        let Some(message) = message else {
            return Ok(out);
        };
        git(&["add", "-A"])?;
        if git(&["diff", "--cached", "--quiet"]).is_ok() {
            return Ok(out);
        }
        git(&["commit", "-q", "-m", &message])?;
        let refspec = format!("HEAD:refs/heads/{target}");
        let pushed = if target == gh.branch {
            git(&["push", "origin", &refspec])
        } else {
            git(&["push", "--force", "origin", &refspec])
        };
        tries += 1;
        match pushed {
            Ok(()) => return Ok(out),
            Err(e) if tries == 6 => return Err(e),
            Err(_) => sleep(Duration::from_secs(tries * 2)),
        }
    }
}

/// Reads the issue and checks that its author may list this repository.
fn prepare(gh: &GitHub, issue: &Value) -> Result<Submission, Error> {
    let internal = Error::Internal;
    let reject = |m: String| Error::Rejected(m);
    let submitter = user(issue).map_err(internal)?;
    // GitHub's clock, no need for ours.
    let date = text(issue, "updated_at").map_err(internal)?[..10].to_string();
    let trusted =
        matches!(issue["author_association"].as_str(), Some("OWNER" | "MEMBER" | "COLLABORATOR"));
    if !trusted {
        check_account(gh, &submitter, &date)?;
    }

    let form = parse_form(issue["body"].as_str().unwrap_or(""), &gh.server).map_err(reject)?;
    let name = code(&form.repo);
    let path = format!("/repos/{}", form.repo);
    let repo = gh
        .find(&path)
        .map_err(internal)?
        .ok_or_else(|| reject(format!("{name} can't be found, or is private")))?;
    let repo_id = repo["id"].as_u64().ok_or_else(|| internal("repository id missing".into()))?;
    let release =
        gh.find(&format!("/repositories/{repo_id}/releases/latest"))
            .map_err(internal)?
            .ok_or_else(|| reject(format!("{name} has no release (pre-releases don't count)")))?;
    // Only people who can write to a repository can publish its releases.
    let own = [&repo["owner"], &release["author"]].iter().any(|u| u["id"] == submitter.id);
    if !own && !trusted {
        return Err(reject(format!(
            "only the owner of {name}, or the person who published its latest release, can list it"
        )));
    }
    Ok(Submission {
        repo_id,
        repo: text(&repo, "full_name").map_err(internal)?.to_owned(),
        submitter,
        tags: form.tags,
        issue: issue["number"].as_u64(),
        date,
        trusted,
    })
}

fn check_account(gh: &GitHub, submitter: &User, date: &str) -> Result<(), Error> {
    let login = &submitter.login;
    let account = gh.get(&format!("/users/{login}")).map_err(Error::Internal)?;
    let created = text(&account, "created_at").map_err(Error::Internal)?;
    let age = days(date).zip(days(created)).map_or(0, |(a, b)| a - b);
    if age < MIN_ACCOUNT_DAYS {
        return Err(Error::Rejected(format!(
            "your GitHub account must be at least {MIN_ACCOUNT_DAYS} days old: \
             edit this issue once it is"
        )));
    }
    let recent = gh
        .repo_get(&format!("/issues?state=all&labels=mod&creator={login}&per_page=50"))
        .map_err(Error::Internal)?;
    let is_today =
        |issue: &&Value| issue["created_at"].as_str().is_some_and(|c| c.starts_with(date));
    let today = recent.as_array().into_iter().flatten().filter(is_today).count();
    if today > MAX_ISSUES_PER_DAY {
        return Err(Error::Rejected(format!(
            "limit of {MAX_ISSUES_PER_DAY} submissions per day reached: \
             edit this issue tomorrow to try again"
        )));
    }
    Ok(())
}

/// The repository and its mods, ready to be written.
fn look(gh: &GitHub, db: &Db, s: &Submission, native: bool) -> Result<(Repo, Found), Error> {
    let mut repo = db.register(s)?;
    repo.native |= native;
    let old = catalog::entries_of(&catalog::entries(db)?, &repo);
    let taken = catalog::taken(db, s.repo_id)?;
    let found =
        catalog::collect(gh, s.repo_id, &mut repo, &taken, &old).map_err(Error::Internal)?;
    if found.entries.is_empty() && !found.needs_review {
        return Err(Error::Rejected(found.problems.join("; ")));
    }
    Ok((repo, found))
}

fn bullets(lines: &[String]) -> String {
    lines.iter().map(|line| format!("- {line}\n")).collect()
}

/// `moddb submit`: a submission issue was opened or edited.
pub fn submit(db: &Db) -> Res<()> {
    let gh = GitHub::from_env()?;
    let n = issue_number()?;
    // Read again: the event may be older than the last edit.
    let issue = gh.repo_get(&format!("/issues/{n}"))?;
    if issue["state"] != "open" || !has_label(&issue, "mod") || issue["user"]["type"] != "User" {
        println!("nothing to do for issue {n}");
        return Ok(());
    }
    let auto = std::env::var("AUTO_PUBLISH").unwrap_or_default() != "false";

    let result = prepare(&gh, &issue).and_then(|s| {
        let needs_review =
            commit(&gh, &gh.branch, || Ok((None, look(&gh, db, &s, false)?.1.needs_review)))?;
        if needs_review || !auto {
            return review(&gh, db, &s, n, needs_review);
        }
        let found = commit(&gh, &gh.branch, || {
            let (repo, found) = look(&gh, db, &s, false)?;
            db.save(s.repo_id, &repo)?;
            catalog::replace(db, &repo, found.entries.clone())?;
            Ok((Some(format!("List {} (#{n})", repo.repo)), found))
        })?;
        let mods: Vec<String> = found
            .entries
            .iter()
            .map(|e| format!("{} {} ({})", code(&e.name), code(&e.version), code(&e.id)))
            .collect();
        let mut body = format!("🎉 Listed:\n\n{}", bullets(&mods));
        if !found.problems.is_empty() {
            body += &format!("\nLeft out:\n\n{}", bullets(&found.problems));
        }
        body += "\nYour next releases will be picked up within a few hours. \
                 To go faster, submit the repository again.";
        gh.comment(n, &body).and_then(|()| gh.close(n, "completed")).map_err(Error::Internal)
    });

    match result {
        Ok(()) => Ok(()),
        Err(Error::Rejected(why)) => gh.comment(
            n,
            &format!(
                "❌ This repository can't be listed yet: {why}.\n\n\
                 Once it is fixed, edit the issue (any change will do) to check it again."
            ),
        ),
        Err(Error::Internal(e)) => {
            gh.comment(
                n,
                "⚠️ Something went wrong on our side. Edit the issue to try again; \
                 if it keeps happening, a maintainer will have a look.",
            )?;
            Err(e)
        }
    }
}

/// Opens a pull request with the link. Once it is merged, `sync` lists the mods.
fn review(gh: &GitHub, db: &Db, s: &Submission, n: u64, native: bool) -> Result<(), Error> {
    let branch = format!("submission/issue-{n}");
    let found = commit(gh, &branch, || {
        let (mut repo, found) = look(gh, db, s, native)?;
        // Ids are only reserved once listed: someone else may take them before the merge.
        repo.mods = db.repos()?.remove(&s.repo_id).map_or(vec![], |known| known.mods);
        db.save(s.repo_id, &repo)?;
        Ok((Some(format!("List {} (#{n})", repo.repo)), found))
    })?;
    let mut body = format!("Submitted by {} in #{n}.\n\n", s.submitter.login);
    for e in &found.entries {
        let native = if e.native { ", **contains DLLs**" } else { "" };
        body += &format!("- {} {}: {}{native}\n", code(&e.id), code(&e.version), e.url);
    }
    if native {
        body += "\nMerging allows this repository to publish DLLs, in its next releases too.\n";
    }
    body += &format!("\nCloses #{n}");
    gh.pull_request(&branch, &format!("Mods: {}", s.repo), &body).map_err(Error::Internal)?;
    let why = if native { " because it contains DLLs" } else { "" };
    let text = format!("✅ Your release is valid. A maintainer will review it{why}.");
    gh.comment(n, &text).map_err(Error::Internal)
}

/// `moddb moderate`: a maintainer added the `remove` or `ban` label.
pub fn moderate(db: &Db) -> Res<()> {
    let gh = GitHub::from_env()?;
    let n = issue_number()?;
    let issue = gh.repo_get(&format!("/issues/{n}"))?;
    let ban = match var("LABEL")?.as_str() {
        "ban" => Some(user(&issue)?),
        "remove" => None,
        l => return Err(format!("unexpected label {l}")),
    };
    let removed = commit(&gh, &gh.branch, || {
        let removed = db.remove(n, ban.as_ref())?;
        catalog::prune(db)?;
        let mut what = Vec::new();
        if !removed.is_empty() {
            what.push(format!("delist {}", removed.join(", ")));
        }
        if let Some(user) = &ban {
            what.push(format!("ban user {}", user.id));
        }
        let message = format!("Moderation: {} (#{n})", what.join(", "));
        Ok(((!what.is_empty()).then_some(message), removed))
    })
    .map_err(Error::text)?;
    let body = match (removed.is_empty(), &ban) {
        (false, _) => format!("🗑️ Delisted by a maintainer: {}.", code(&removed.join(", "))),
        (true, Some(_)) => "🚫 Closed by a maintainer.".into(),
        (true, None) => "No listed repository comes from this issue, nothing was removed. \
                         Put the label on the issue that listed it (linked from the README)."
            .into(),
    };
    gh.comment(n, &body)?;
    if !removed.is_empty() || ban.is_some() {
        gh.close(n, "not_planned")?;
    }
    Ok(())
}

/// `moddb sync`: regularly, and after a push by a person. Follows the new releases, and
/// creates the labels: issue forms ignore the missing ones.
pub fn sync(db: &Db) -> Res<()> {
    let gh = GitHub::from_env()?;
    for (name, color, text) in LABELS {
        gh.ensure_label(name, color, text)?;
    }
    let problems =
        commit(&gh, &gh.branch, || Ok((Some("Update catalog".into()), catalog::refresh(db, &gh)?)))
            .map_err(Error::text)?;
    for problem in problems {
        println!("::warning::{}", catalog::plain(&problem, 500));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GH: &str = "https://github.com";

    #[test]
    fn form() {
        let body = |repo: &str, check: &str| {
            format!(
                "### Repository\r\n\r\n{repo}\r\n\r\n### Tags\r\n\r\ntrack, hacked, bike\r\n\r\n\
                 ### Agreement\r\n\r\n- [{check}] I agree"
            )
        };
        let form = parse_form(&body("https://github.com/me/my-mod", "X"), GH).unwrap();
        let tags = vec!["track".into(), "bike".into()];
        assert_eq!(form, Form { repo: "me/my-mod".into(), tags });
        assert!(parse_form(&body("me/my-mod", " "), GH).is_err());
        assert!(parse_form(&body("_No response_", "x"), GH).is_err());
        assert!(parse_form("", GH).is_err());
    }

    #[test]
    fn repository_names() {
        for ok in ["a/b", "https://github.com/a/b.git", " https://github.com/a/b/releases/tag/v1 "]
        {
            assert_eq!(repo_name(ok, GH).as_deref(), Some("a/b"), "{ok}");
        }
        for bad in ["", "a", "a/", "a/..", "../b", "a/b?x=1", "a b/c", "https://evil.com/a/b"] {
            assert_eq!(repo_name(bad, GH), None, "{bad}");
        }
    }

    #[test]
    fn dates() {
        assert_eq!(days("1970-01-01"), Some(0));
        assert_eq!(days("2000-03-01T00:00:00Z"), Some(11017));
        assert_eq!(days("2024-03-01").unwrap() - days("2024-02-28").unwrap(), 2);
        assert_eq!(days("nope"), None);
    }

    /// The form and the bot must agree on every field and choice.
    #[test]
    fn matches_issue_form() {
        let form = include_str!("../../.github/ISSUE_TEMPLATE/1-add-mod.yml");
        for field in ["Repository", "Tags", "Agreement"] {
            assert!(form.contains(&format!("label: {field}\n")), "{field}");
        }
        for tag in TAGS {
            assert!(form.contains(&format!("        - {tag}\n")), "{tag}");
        }
    }
}
