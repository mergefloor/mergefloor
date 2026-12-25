# Contribute

1. Open an issue first for a large change, so we can agree on it.
2. Run `pnpm install`, then `pnpm demo` to see the page with invented data.
3. Run `pnpm typecheck` and `pnpm test` before you push. `pnpm lint` shows warnings from [eslint-config-agent](https://github.com/tupe12334/eslint-config-agent); do not add new ones. CI also checks line limits with linecheck, builds the Docker image and scans the history for secrets.
4. Open a pull request with one topic. Write why the change is necessary, and close its issue with `Closes #12`.

Write page texts in short, plain sentences. Never put real repo names, people or tokens in tests, pictures or examples.
