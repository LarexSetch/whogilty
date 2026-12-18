# Step 4: Tasks Page

Manage tasks and see their status in the UI.

Needs: [step 2](02-start-snapshot.md).

## Behaviour

* A third page, Tasks, next to Graph and Skills. The single switch button only works for two pages, so replace it with
  one button per page and mark the current one.
* Four columns: Create, Todo, Progress, Done, with the number of tasks in each. Newest first.
* Selecting a task shows title, description, status, dates, start commit and whether a snapshot exists.
* Add opens an empty form. Title and description are editable only in Create and Todo.
* One button moves the task to the next status. Starting a task in the UI asks for the start commit, which may stay
  empty, and explains that an evaluation needs it.
* The start commit can be set later.
* Delete asks for confirmation and says that the snapshot is deleted too.
* Errors appear next to the form and keep what was typed.
* All text is set with `textContent`: task text can come from agents.

The project is chosen by the token, as today.

## Changes

* `docs/specs.md`, `README.md`: UI section.
* `ui/src/api.ts`: types and calls. `ui/src/tasks.ts` (new): the page, in the style of `SkillsView`.
* `ui/index.html`, `ui/src/main.ts`, `ui/src/style.css`.

## Done When

* A task can go from Create to Done only with the UI.
* The Graph and Skills pages work as before; `npm test` and `npm run build` pass.
