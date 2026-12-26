# .mica

This directory was created by Mica, a project management tool that keeps tasks next to the code. `mica init` and `mica start` create it. Mica keeps the project's plan here, in plain files, so that the plan is committed, branched, reviewed and reverted together with the code.

## Inside this repository

Mica writes only to `.mica/` in the repository:

- `specs/<a>/<b>/<c>/<specId>/` — one directory per Spec (the specification of something as settled), with the tasks done on it.
  - `README.md` — the Spec: YAML frontmatter (title, category, child Specs, tags) and a Markdown body.
  - `tasks/<taskId>.md` — a task of the Spec: YAML frontmatter (title, status, dates, assignee, reviewer, …) and a Markdown body.
  - `comments/<commentId>.md` — a comment on one of the Spec's tasks.
  - `events.jsonl` — the history of the Spec and its tasks, one change per line.
  - `responder-runs.jsonl` — the record of finished agent runs on its tasks.
  - `img/`, `csv/`, `figure/`, `sketch/` — images, tables, diagrams and hand drawings the bodies refer to.
- `categories/<categoryId>.md` — the categories Specs are grouped into.
- `project.json` — the project's name, id and storage layout.
- `config.json` — project settings shared by everyone (workflow, statuses, …).
- `order.json` — the order of Specs, tasks and categories in the views.
- `sync.json` — where the project syncs to, when sync with Mica Server is set up.
- `assets/` — shared images; `mica init` puts sample ones here.
- `saved_views.json` — views saved for the whole team.
- `people.json` — the display names of the people on the project.
- `README.md` — this file. Mica writes it only when it is missing; edit or replace it as you like.

## Outside this repository

What is private to a person, secret, or specific to a machine or a working tree never goes into `.mica/`. Mica keeps it here instead:

- `~/.mica/server/` — the local server's accounts, sessions, signing secret and agent launch settings (`responder.json`). Owner-only access.
- `~/.mica/projects/<projectId>/` — your own data for this project (stars, notifications, chats) and the project's members, roles and invites. Shared by every clone and worktree of the project on this machine.
- `~/.mica/credentials.json` — the CLI's sign-in to Mica Server (`mica login`).
- `~/.mica/cache/` — the CLI's cache (`mica cache`).
- `.git/mica/` (`.git/worktrees/<name>/mica/` in a linked worktree) — state that differs per working tree: collaborative-editing state, sync bases and conflicts, agent runs in flight. Git never tracks this directory. Outside a git work tree it goes to `~/.mica/projects/<projectId>/`.
- `~/.config/mica/` (or `$XDG_CONFIG_HOME/mica/`) — CLI preferences such as the language.
- The browser keeps screen preferences (theme, column widths, drafts) in its own storage.

`MICA_HOME` and `MICA_SERVER_HOME` relocate `~/.mica` and `~/.mica/server`. Server logs are printed to the terminal running `mica start`; Mica writes no log files.

## Git

Everything Mica writes inside the repository is meant to be committed: commit `.mica/` as a whole, alongside the code it plans. There is nothing in it to ignore, because what must not be committed is kept outside the repository (above).

Mica never creates or edits a `.gitignore`, neither yours nor one inside `.mica/`. `mica lint` warns when a file of private or per-worktree state left by an older version is still tracked under `.mica/`.
