# CLAUDE.md (AXIOM, Rust)

Rust rewrite of AXIOM (server and Raspberry Pi maintenance). Plan: `docs/plan.md`. The behaviour reference is the Bash version in the repo `chandrilan/axiom` (read-only, never change it from here).

1. Run `make check` before every commit. It must pass.
2. Deviations from current behaviour and anything new go into `docs/vorschlaege.md` first; implement only after the operator approved (status `abgenommen`). Proposals of any kind are welcome (features, removal, order, behaviour, result, way of implementation). **Permanent and mandatory:** whenever an AI has an idea or notices anything conceivably better, from a tiny tweak to a full rewrite or removal, it MUST propose it; never keep something just because it is so. The operator always decides.
3. No production actions on server or Pi. Give the operator commands as one block; he runs them and sends the output.
4. After changes: commit (Conventional Commits) and push directly to `main`. No branches, no PRs.
5. Code, identifiers, CLI text and comments in English; project docs in German.
6. No `unsafe` (forbidden), no new dependency without a short entry in `DECISIONS.md`.
7. Docs stay slim: `README.md`, `ARCHITECTURE.md`, `DECISIONS.md`, `CHANGELOG.md`, this file, `docs/`. No other process documents.
8. Keep the progress section at the top of `docs/plan.md` current (emoji bars, status icons): update it in the same commit as any progress.
