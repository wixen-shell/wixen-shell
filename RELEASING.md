# Releasing Wixen-Shell

A release is a tag `vX.Y.Z` pushed to GitHub: the **Release** workflow builds the installer and
makes a draft GitHub release with it, its notes taken from `CHANGELOG.md`. Once published, every
installed Wixen-Shell offers it within a day (`wixen:update_check`, while the repository is
public).

## While developing

Note every visible change, as it is made, in a `## [Unreleased]` section at the top of both
`CHANGELOG.md` and `docs/fr/CHANGELOG.md`. The What's new window and the update check skip that section.

## Making a release

The examples use version `0.2.0`.

1. **Pick the number.** While in `0.x`: `0.(x+1).0` for new features or a change the
   configuration or `wxm` must follow; `0.x.(y+1)` for fixes only.
2. **Set the version** in `Cargo.toml` (`[workspace.package] version`), then build so that
   `Cargo.lock` follows:
   ```powershell
   cargo build --release
   ```
3. **Date the changelogs.** In both files, `## [Unreleased]` becomes `## [0.2.0] - 2026-12-15`.
4. **Run the tests.** One fails if the version in `Cargo.toml` has no section in both changelogs:
   ```powershell
   cargo test --workspace
   ```
5. **Build the installer** and install it over your version; the What's new window must show
   at its start:
   ```powershell
   .\installer\build.ps1
   .\target\installer\Wixen-Shell-Setup-0.2.0.exe
   ```
6. **Commit, tag and push:**
   ```powershell
   git commit -am "Release 0.2.0"
   git tag -a v0.2.0 -m "Wixen-Shell 0.2.0"
   git push origin main v0.2.0
   ```
7. **Wait for the workflow** (Actions tab, **Release**). It checks that the tag matches the
   version in `Cargo.toml`, builds the installer and makes the draft release.
8. **Publish.** On the Releases page, open the draft with its pencil (Edit) button, check the
   notes and the attached `Wixen-Shell-Setup-0.2.0.exe`, tick **Set as the latest release**,
   then **Publish release**.

A published release is offered to every user within a day: read the draft well before
publishing it.

## If the workflow fails

Fix the cause, delete the tag (and the draft release, if one was made), then start again at
step 6:

```powershell
git tag -d v0.2.0
git push origin :refs/tags/v0.2.0
```

## Good to know

- The installer is not signed: Windows SmartScreen warns before running it. The workflow
  attests it instead (`gh attestation verify`) and adds its SHA-256 to the release notes.
- Run by hand (Actions, **Release**, Run workflow), the workflow only builds the installer, as an
  artifact of the run.
- The release notes are made by `installer\release-notes.ps1`, which can be run locally:
  `.\installer\release-notes.ps1 0.2.0`.
