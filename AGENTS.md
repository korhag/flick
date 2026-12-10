# Updating Flick

- For each delivered app change, increment the version in `Cargo.toml` and regenerate `Cargo.lock`. Use the next patch version by default for local builds.
- Record every delivered change, including installer and updater changes, in the new version entry at the top of `CHANGELOG.md`. Use an ISO date and user-facing notes grouped under Added, Changed, or Fixed as applicable. Preserve previous entries.
- The viewer reads its build version from Cargo. Verify the running version and reinstall the binary when a task includes deploying to the local desktop.
