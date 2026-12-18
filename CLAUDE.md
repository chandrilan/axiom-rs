# CLAUDE.md (AXIOM, Rust)

Rust rewrite of AXIOM (server and Raspberry Pi maintenance). Plan: `docs/plan.md`.

1. Run `make check` before every commit that changes more than documentation. It must pass. Documentation-only commits (only `docs/` and top-level `*.md`) skip it (operator 2026-12-11); the pre-push hook applies the same rule.
2. Deviations from current behaviour and anything new go into `docs/proposals.md` first; implement only after the operator approved (status `approved`). Proposals of any kind are welcome (features, removal, order, behaviour, result, way of implementation). **Permanent and mandatory:** whenever an AI has an idea or notices anything conceivably better, from a tiny tweak to a full rewrite or removal, it MUST propose it; never keep something just because it is so. The operator always decides.
3. No production actions on server or Pi. Give the operator commands as one block; he runs them and sends the output.
4. After changes: commit (Conventional Commits) and push directly to `main`. No branches, no PRs.
5. Code, identifiers, CLI text, comments, file names and status words in English; prose of the project docs in German.
6. No `unsafe` (forbidden), no new dependency without a short entry in `DECISIONS.md`.
7. Docs stay slim: `README.md`, `ARCHITECTURE.md`, `DECISIONS.md`, `CHANGELOG.md`, this file, `docs/`. No other process documents.
8. Keep the progress section at the top of `docs/plan.md` current (emoji bars, status icons): update it in the same commit as any progress.
9. A real incident (not an idea) ends in code, not in a report: a test with the real excerpt as fixture, a proposal for the *class* of the failure instead of the single case (network drop, crashed or hung tool, half-finished state after an abort, silent connection loss, clashing runs, disk/USB dropout, the alert channel itself failing), and one line in `docs/betrieb.md` under "Typische Störungen". No new kind of document (operator 2026-12-18).

## Session-Verwaltung

- Eine Session für eine zusammenhängende Aufgabe möglichst lange fortführen. Nicht allein wegen Nachrichtenanzahl, Kontextverbrauch oder Komprimierung wechseln.
- Eine neue Session beginnen, wenn eine inhaltlich unabhängige Aufgabe startet und der bisherige Gesprächskontext keinen wesentlichen Vorteil mehr bietet.
