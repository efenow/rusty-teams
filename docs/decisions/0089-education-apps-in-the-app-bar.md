---
status: proposed
date: 2026-12-15
superseded-by:
---

# ADR 0089: Education apps in the app bar (fork exception)

## Context

`ROADMAP.md` lists "Personal apps in the app bar" as out of scope: they sit outside chat and channels, and `GUARDRAILS.md` forbids UI for features we do not build. In a school tenant, Teams pins Assignments (and for teachers Grades and Insights) to the app bar, and students find their work there. Without it, a student has to open Teams web for class work, which defeats the client.

Options: keep the exclusion and reach assignments only from class teams; open the apps in the browser from a link; or show the education apps in the app bar for education accounts only.

## Decision

In this fork, education accounts get the education apps in the app bar, as Teams shows them: Assignments first, then the others the account has. The exclusion stays for every other personal app and for non-education accounts, which see no change. An entry appears only when its feature works (native or embedded); nothing is shown as a placeholder.

## Consequences

- Students reach Assignments in one click, as in Teams.
- The exception is fork-only. Upstream keeps the roadmap exclusion until a maintainer accepts a feature request.
- Education detection must be reliable, because it decides whether the app bar changes at all.
