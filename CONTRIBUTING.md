# Contribute

1. Open an issue first for a large change, so we can agree on it.
2. Run `cargo run -- --demo` to see the page with invented data.
3. Run `cargo fmt`, `cargo clippy --workspace --exclude mergefloor-hosted --all-targets` and `cargo test --workspace --exclude mergefloor-hosted` before you push. For the hosted version, run `worker-build --release` and `pnpm test` in `crates/hosted`. CI also checks line limits with linecheck, builds the Docker image and scans the history for secrets.
4. Open a pull request with one topic. Write why the change is necessary, and close its issue with `Closes #12`.

Write page texts in short, plain sentences. Never put real repo names, people or tokens in tests, pictures or examples.
