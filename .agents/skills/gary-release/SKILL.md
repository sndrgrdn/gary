---
name: gary-release
description: Release a new Gary version. Use when asked to cut, ship, or publish a release.
---

# Release Gary

Follow these steps to cut and publish a Gary release.

1. Inspect the commits and file changes since the newest tag:

	```sh
	last="$(git tag --list 'v*' --sort=-v:refname | head -1)"
	git log --no-merges --format='%h %s' "$last"..origin/main
	git diff --stat "$last"..origin/main
	```

2. Check documentation against the delta. For every changed Capability, configuration key, command, or default, search `README.md`, `docs/`, and `AGENTS.md`. Fix stale text before writing release notes.
3. Update `## Unreleased` in `CHANGELOG.md` to cover the delta, grouped by user-facing area. Put `### Upgrading` first and `### Fixes` last. Write for Gary users: what they can now do, what changed, and what they must change. Omit refactors, tests, CI, and tooling.
4. Choose the version number. Before `1.0`, bump the minor version when the release adds new behavior or upgrade steps. Bump the patch version when the release contains only fixes.
5. When the user asked to cut or publish a release, proceed directly without pausing for a separate confirmation prompt. Otherwise, present the proposed version, `## Unreleased` text, and checked docs for approval.
6. Commit the changelog and doc fixes, push them to `main`, and wait for CI to pass on that commit.
7. Run `just release <version>` from a clean `main` branch. Confirm that the Developer ID Application certificate and `GaryNotary` notarytool profile exist in the keychain. To build, notarize, and write `dist/` without publishing, run `just package <version>`. If a step fails, rerun the same command. It reuses the `Release <version>` commit, and a published release retries only the Homebrew tap update.
8. Verify both release artifacts before reporting completion:
   - `gh release view v<version>` lists the release notes, zip archive, checksum, and cask.
   - `gh api repos/sndrgrdn/homebrew-tap/contents/Casks/gary.rb -q .content | base64 -d` matches `<version>`.
