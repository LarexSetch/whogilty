import type { BeforeEntry, Proposal, ProposedOp, ReplayDifference, ReplayResult } from "./api";

type Effect = "added" | "changed" | "removed";

/** A line "name: before → after"; a missing side means that there was or will be nothing. */
interface Detail {
  name: string;
  before?: string;
  after?: string;
}

interface Change {
  effect: Effect;
  /** Links are counted apart from units, files and documents. */
  isLink: boolean;
  title: string;
  details: Detail[];
}

/** Not only a color: every effect has its own sign and its name. */
const SIGNS: Record<Effect, string> = { added: "+", changed: "~", removed: "−" };
const UNIT_CHARS = 80;

const text = (value: unknown) => (typeof value === "string" ? value : "");
const fields = (value: unknown) => (value ?? {}) as Record<string, unknown>;

/** Puts the ops into words, with the values from `before`. */
class Describer {
  private readonly created: Map<string, string>;

  constructor(private readonly proposal: Proposal) {
    const units = proposal.ops.filter((op) => op.op === "create_unit");
    this.created = new Map(units.map((op) => [op.opid, text(op.description)]));
  }

  /** An op that this version of the page does not know is shown as it is. */
  describe(op: ProposedOp): Change {
    switch (op.op) {
      case "create_unit":
        return {
          effect: "added",
          isLink: false,
          title: "New unit",
          details: this.texts(op, null, ["description", "bound"]),
        };
      case "update_unit":
        return this.element(op, "unit", `Unit ${this.unit(op.id)}`, ["description", "bound"]);
      case "replace_file":
        return this.element(op, "file", `File ${text(op.id)}`, ["responsibility", "bound"]);
      case "replace_doc":
        return this.element(op, "doc", `Document ${text(op.id)}`, ["summary"]);
      case "remove_file":
        return this.removal(op, "file", `File ${text(op.id)}`, ["responsibility", "bound"]);
      case "remove_doc":
        return this.removal(op, "doc", `Document ${text(op.id)}`, ["summary"]);
      case "link_file_to_unit":
        return link("added", `File ${text(op.fileId)} in unit ${this.target(op)}`);
      case "unlink_file_to_unit":
        return link("removed", `File ${text(op.fileId)} in unit ${this.target(op)}`);
      case "link_doc_to_unit":
        return link("added", `Document ${text(op.docId)} in unit ${this.target(op)}`);
      case "unlink_doc_to_unit":
        return link("removed", `Document ${text(op.docId)} in unit ${this.target(op)}`);
      case "link_file_to_file":
      case "unlink_file_to_file":
        return this.relation(op);
      case "link_units":
      case "unlink_units":
        return this.hierarchy(op);
      case "link_skill":
      case "unlink_skill": {
        const target = op.type === "unit" ? `unit ${this.target(op, "targetId")}` : `${text(op.type)} ${text(op.targetId)}`;
        return link(op.op === "link_skill" ? "added" : "removed", `Skill ${text(op.skillId)} for ${target}`);
      }
      default:
        return { effect: "changed", isLink: false, title: op.op, details: [{ name: "op", after: JSON.stringify(op) }] };
    }
  }

  private value(kind: BeforeEntry["kind"], ...id: unknown[]): unknown {
    const found = this.proposal.before.find(
      (entry) => entry.kind === kind && entry.id.length === id.length && entry.id.every((part, i) => part === id[i]),
    );
    return found?.value ?? null;
  }

  /** A unit by its description: ids mean nothing to a reader. */
  private unit(id: unknown): string {
    const description = this.created.get(text(id)) ?? this.proposal.units[text(id)];
    return description ? `“${shorten(description)}”` : text(id);
  }

  private target(op: ProposedOp, field = "unitId"): string {
    return this.unit(op[field] ?? op.unitOpid);
  }

  /** The texts that differ; a field that the op does not name stays as it is. */
  private texts(op: ProposedOp, before: unknown, names: string[]): Detail[] {
    return names
      .filter((name) => typeof op[name] === "string" && op[name] !== fields(before)[name])
      .map((name) => ({ name, before: before === null ? undefined : text(fields(before)[name]), after: text(op[name]) }));
  }

  private element(op: ProposedOp, kind: BeforeEntry["kind"], title: string, names: string[]): Change {
    const before = this.value(kind, op.id);
    return { effect: before === null ? "added" : "changed", isLink: false, title, details: this.texts(op, before, names) };
  }

  private removal(op: ProposedOp, kind: BeforeEntry["kind"], title: string, names: string[]): Change {
    const before = fields(this.value(kind, op.id));
    const details: Detail[] = names.map((name) => ({ name, before: text(before[name]) }));
    const list = (name: string) => (Array.isArray(before[name]) ? (before[name] as unknown[]) : []);
    const lost: [string, string[]][] = [
      ["in units", list("units").map((id) => this.unit(id))],
      ["relations", list("relations").map((r) => `${text(fields(r).source)} → ${text(fields(r).target)}`)],
      ["skills", list("skills").map(text)],
    ];
    details.push(...lost.filter(([, all]) => all.length).map(([name, all]) => ({ name, before: all.join(", ") })));
    return { effect: "removed", isLink: false, title, details };
  }

  private relation(op: ProposedOp): Change {
    const before = this.value("relation", op.sourceFileId, op.targetFileId);
    const title = `Relation ${text(op.sourceFileId)} → ${text(op.targetFileId)}`;
    const old = before === null ? undefined : text(before);
    if (op.op === "unlink_file_to_file") return link("removed", title, [{ name: "summary", before: old }]);
    return link(before === null ? "added" : "changed", title, [{ name: "summary", before: old, after: text(op.summary) }]);
  }

  private hierarchy(op: ProposedOp): Change {
    const childs = Array.isArray(op.childs) ? op.childs : [];
    const parent = this.target(op);
    const isLinked = op.op === "link_units";
    const details = childs.map((child): Detail => {
      const old = this.value("parent", child);
      return {
        name: this.unit(child),
        before: old === null ? "no parent" : `in ${this.unit(old)}`,
        after: isLinked ? `in ${parent}` : "no parent",
      };
    });
    return link("changed", `${isLinked ? "Move units into" : "Take units out of"} ${parent}`, details);
  }
}

function link(effect: Effect, title: string, details: Detail[] = []): Change {
  return { effect, isLink: true, title, details };
}

/** The proposed graph changes in words, with the score before and after and the result of the replay check. */
export function proposalElements(proposal: Proposal, scores: { before: string; after: string }): HTMLElement[] {
  const describer = new Describer(proposal);
  const list = document.createElement("ol");
  list.className = "changes";
  list.append(
    ...proposal.ops.map((op) => {
      const change = describer.describe(op);
      const item = document.createElement("li");
      item.append(
        element("span", `${SIGNS[change.effect]} ${change.effect}`, `flag ${change.effect}`),
        element("strong", change.title),
        ...change.details.map(detailElement),
        element("div", `Reason: ${proposal.why[op.opid] ?? "none"}`, "muted"),
      );
      return item;
    }),
  );
  return [
    element("h3", "Proposed changes of the graph"),
    element("p", `${countChanges(proposal)}. Score: ${scores.before} before, ${scores.after} with these changes.`),
    ...replayElements(proposal.replay),
    list,
  ];
}

/** For example "3 entries removed, 1 entry changed, 2 links added". */
export function countChanges(proposal: Proposal): string {
  const describer = new Describer(proposal);
  const changes = proposal.ops.map((op) => describer.describe(op));
  const parts: string[] = [];
  for (const [isLink, one, many] of [[false, "entry", "entries"], [true, "link", "links"]] as const) {
    for (const effect of ["removed", "changed", "added"] as const) {
      const count = changes.filter((change) => change.isLink === isLink && change.effect === effect).length;
      if (count) parts.push(`${count} ${count === 1 ? one : many} ${effect}`);
    }
  }
  return parts.join(", ");
}

function detailElement(detail: Detail): HTMLElement {
  const line = element("div", `${detail.name}: `, "detail");
  if (detail.before !== undefined) line.append(element("del", detail.before || "(empty)"));
  if (detail.before !== undefined && detail.after !== undefined) line.append(" → ");
  if (detail.after !== undefined) line.append(element("ins", detail.after || "(empty)"));
  return line;
}

function replayElements(replay: ReplayResult | null): HTMLElement[] {
  if (!replay || !replay.confidence || replay.confidence === "not_checked") {
    return [
      element("p", "⚠ Not checked with searches of other tasks: there is no other evaluated task to repeat.", "warning"),
    ];
  }
  const [tasks, lost, gained] = [replay.tasks ?? [], replay.lost ?? [], replay.gained ?? []];
  const noise = replay.noise ? ` Useless results: ${replay.noise.before} before, ${replay.noise.after} after.` : "";
  const parts = [
    element(
      "p",
      `Checked with ${replay.queries ?? 0} searches of ${tasks.length} other tasks: ${lost.length} useful results lost, ${gained.length} gained.${noise}`,
    ),
  ];
  if (replay.confidence === "weak") {
    parts.unshift(element("p", "⚠ The check with other tasks is weak: there are only a few of them.", "warning"));
  }
  for (const [name, differences] of [["Lost", lost], ["Gained", gained]] as const) {
    if (differences.length) parts.push(element("p", `${name}: ${differences.map(differenceText).join("; ")}`));
  }
  if (replay.suggestion) {
    const threshold = replay.suggestion.threshold;
    parts.push(
      element("p", `Suggestion: similarityThreshold ${threshold}. It is a setting of the server and is not changed here.`, "muted"),
    );
  }
  return parts;
}

const differenceText = (d: ReplayDifference) => `${d.kind} ${d.ref} (${d.tool} “${d.query}”)`;

const shorten = (value: string) => (value.length > UNIT_CHARS ? `${value.slice(0, UNIT_CHARS)}…` : value);

/** Text is only ever set as text: it comes from an agent. */
function element(tag: string, content: string, className = ""): HTMLElement {
  const created = document.createElement(tag);
  created.textContent = content;
  if (className) created.className = className;
  return created;
}
