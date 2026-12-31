# tt3-mod-db

Mods for TT Isle of Man: Ride on the Edge 3, installed from the **Explore** page of Trophy Loader.

**[Add your mod](../../issues/new?template=1-add-mod.yml)**

This repository contains no mods. It only links to the releases of their authors, and everything
is downloaded from there.

## Mods

<!-- catalog:start -->
<table>
<tr><th>Mod</th><th>Author</th><th>Release</th><th></th></tr>
<tr><td><a href="https://github.com/KaliLugu/black-gsxr-tt3mods"><b>Black GSX-R</b></a> 1<br><sub><code>black_gsxr</code> livery</sub></td><td><a href="https://github.com/KaliLugu">KaliLugu</a></td><td><a href="https://github.com/KaliLugu/black-gsxr-tt3mods/releases/download/v1.0.0/black_gsxr.zip">v1.0.0</a><br><sub>2026-12-08, 28 KB</sub></td><td><a href="../../issues/new?template=2-report-mod.yml&amp;mod-id=black_gsxr">report</a></td></tr>
<tr><td><a href="https://github.com/KaliLugu/ghostrider-tt3mods"><b>GhostRider</b></a> 1.2.0<br><sub><code>ghostrider</code> native code, track, bike</sub></td><td><a href="https://github.com/KaliLugu">KaliLugu</a></td><td><a href="https://github.com/KaliLugu/ghostrider-tt3mods/releases/download/v1.2.0/ghostrider-1.2.0.zip">v1.2.0</a><br><sub>2026-12-22, 155.7 MB</sub></td><td><a href="../../issues/new?template=2-report-mod.yml&amp;mod-id=ghostrider">report</a></td></tr>
<tr><td><a href="https://github.com/KaliLugu/TT3-mods-gsxr1000-400hp"><b>GSX-R1000R 400 ch</b></a> 2<br><sub><code>gsxr1000_400ch</code> bike</sub></td><td><a href="https://github.com/KaliLugu">KaliLugu</a></td><td><a href="https://github.com/KaliLugu/TT3-mods-gsxr1000-400hp/releases/download/v1.0.0/gsxr1000_400ch.zip">v1.0.0</a><br><sub>2026-12-24, 4 KB</sub></td><td><a href="../../issues/new?template=2-report-mod.yml&amp;mod-id=gsxr1000_400ch">report</a> · <a href="../../issues/1">issue</a></td></tr>
<tr><td><a href="https://github.com/KaliLugu/nurburgring-tt3-mods"><b>Nürburgring Nordschleife</b></a> 20<br><sub><code>nurburgring</code> track</sub></td><td><a href="https://github.com/KaliLugu">KaliLugu</a></td><td><a href="https://github.com/KaliLugu/nurburgring-tt3-mods/releases/download/1.0.0/nurburgring.zip">1.0.0</a><br><sub>2026-12-31, 712.6 MB</sub></td><td><a href="../../issues/new?template=2-report-mod.yml&amp;mod-id=nurburgring">report</a> · <a href="../../issues/2">issue</a></td></tr>
</table>
<!-- catalog:end -->

## Add a mod

1. Publish a release in a public GitHub repository of yours, with the mod's `.zip` attached. The
   zip must follow the TT3 mod format (`mod.toml`, format 1 or 2).
2. [Fill in the form](../../issues/new?template=1-add-mod.yml) with the link to the repository.

The release is checked automatically and listed within a few minutes. If something is wrong, the
bot says what.

- **Updates are automatic**: publish a new release, it is picked up within a few hours. To go
  faster, or to know why a release is ignored, submit the repository again.
- A release can contain several mods, one per `.zip`: attach the ones yours depends on.
- Only the latest release counts, pre-releases don't. If it is broken, the previous version stays
  listed as long as its file is online.
- A mod `id` belongs to the first repository that uses it.
- Mods with DLLs are reviewed by a maintainer the first time.
- GitHub account at least 30 days old, 3 new repositories and 10 submissions per day.

## Use the database

`https://raw.githubusercontent.com/KaliLugu/tt3-mod-db/HEAD/index.json` lists every mod:

| Field | Content |
|---|---|
| `id`, `name`, `version`, `format`, `dependencies` | What identifies the mod, from its `mod.toml` |
| `author`, `repo`, `tag`, `published` | Where it comes from |
| `url`, `size`, `sha256` | The file in the author's release |
| `asset` | GitHub's id for that file: greater means newer |
| `native` | Contains DLLs |
| `tags` | Chosen by the author in the form |

Descriptions and banners are not here: read them in the author's zip (GitHub accepts `Range`
requests, so there is no need to download it all). Always check the `sha256`: if it differs, the
author replaced the file, and the index will follow within a few hours.

## How it works

`repos/` and `moderation.json` are the source: one small file per listed repository, named after
its GitHub id, which survives renames. The bot generates `index.json` and the table above: don't
edit them. It downloads each new archive once to check it, then throws it away.

The check proves that an archive is a valid mod, **not that it is harmless**: that part relies on
the review of DLLs, on reports and on the labels below.

## Moderation

| Action | How |
|---|---|
| Delist a repository | Label `remove` on the issue that listed it (linked from the table) |
| Also block its author | Label `ban` instead: everything they submitted is delisted |
| Accept a mod with DLLs | Merge the bot's pull request. The repository's next releases are then trusted |
| Review every new repository | Repository variable `AUTO_PUBLISH` = `false` |
| Undo a removal or a ban | Edit `moderation.json` |

A repository added by hand has no issue: delete its file in `repos/`. Copies already installed
stay on the players' computers.

## Setup

1. Push to `master`, in a public repository. The `Catalog` workflow creates the labels, and the form
   is ready.
2. Settings → Actions → General → **Allow GitHub Actions to create and approve pull requests**,
   for the mods to review.
3. The bot pushes to `master`: a branch protection rule must let it through.

GitHub pauses scheduled workflows after 60 days without any commit: re-enable `Catalog` in the
Actions tab if that happens.

## Development

```sh
cargo test --manifest-path tool/Cargo.toml
cargo run --manifest-path tool/Cargo.toml -- add owner/name 2026-12-08 track   # by hand
cargo run --manifest-path tool/Cargo.toml -- refresh                           # index and table
```

`tool/src/archive.rs` and `tool/src/manifest.rs` are copies of the same files in Trophy Loader:
when the mod format changes there, copy them again. New tag: add it to `tool/src/bot.rs` and to
the form.
