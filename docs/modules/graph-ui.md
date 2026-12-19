# Graph UI

Part of the [specification](../specs.md).

## Graph UI Requirements

* Implements rendering of the graphical interface. A list in the header selects the project; the choice is saved in the browser. Changing it asks before unsaved text is lost
* UI is editable: it may change data through the Backend API
* One button per page in the top right corner: Graph, Skills and Tasks. The button of the current page is marked
* Graph page: displays the graph of relations between elements while attempting to arrange all objects with minimal crossings. Skills are not shown here. The unit hierarchy is drawn as lines `Unit -involve-> Child unit` (no nested blocks), and the details of a unit list its parent and child units
* Skills page is split into two parts. Skills are shown only on this page:
  * Sidebar: the list of all skills, an Add button, and a Delete button on each skill (`DELETE /api/skill/{id}`)
  * Editing: a form with 3 fields (id, description, explanation) for the skill selected in the sidebar, or for a new one after Add; saving sends `PUT /api/skill/{id}`. The id field is editable only for a new skill. All three fields are required: Save is refused while any field is empty or the id does not match the id format, and a 400 or 422 from the backend is shown next to the form without changing the saved skill
* Tasks page is split into two parts:
  * Board: four columns, Create, Todo, Progress and Done, each with the number of its tasks, newest first, and an Add button
  * Details of the selected task: title, description, status, dates, start commit and whether a snapshot exists. Add opens an empty form
  * Title and description are editable only in Create and Todo
  * One button moves the task to the next status. Unsaved text must be saved first. Starting a task asks for the start commit, which may stay empty, and explains that an evaluation needs it. The start commit can be set or corrected in Progress and Done
  * Delete asks for confirmation and says that the snapshot and the evaluations are deleted too
  * Errors are shown next to the form and keep what was typed
  * Task text can come from agents, so it is only ever set as text, never as HTML
* [Evaluations](../domains/evaluation.md) of a task are on the Tasks page:
  * The card of a Done task shows the status and the score of its last evaluation
  * A Done task has an Evaluate button with the choice Claude or OpenCode. If the task cannot be evaluated, the button is disabled and the reason is shown: no start commit, no snapshot, one is already running or waits for a review. Below it is the list of its evaluations
  * If an evaluation stays `queued` for more than a minute, the page says that the runner may not be running
  * An opened report takes the place of the board: summary with one sentence why it passed or not, comparison of A and B with the difference, score of every iteration of B. `Not comparable` and `contaminated` are shown with their reason. See [evaluation-runner.md](../evaluation-runner.md#comparison) for the metrics
  * The calls are loaded only when a run is selected, with a filter by source and class. A call opens to its items with flag, `stale` mark, reason, evidence, and whether a rule or the Critic decided. Flags are shown with a sign and their name, not only by color
  * The state is refreshed every 5 seconds, only while an evaluation is active and the page is visible. A refresh closes nothing that is open, unless the run itself was reported again
  * Cancel asks for confirmation
  * In `review`, `accepted` and `rejected` the report shows the proposed graph changes: each one in words with the values before and after and its reason, the score before and after, and the result of the replay check with a warning if it was weak or not checked
  * Approve asks for confirmation and names the number of added, changed and removed entries and links. Reject asks for a reason, which may stay empty. There is no partial approval

## Configuration

The UI calls the address it was loaded from. Only its dev server has a setting:

```
API_HOST=http://localhost:2033   # the whogilty that gets the /api calls
```
