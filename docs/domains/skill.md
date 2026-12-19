# Skill

A reusable way of doing work in the project: a convention, a recipe or a checklist. A skill can be used by units, files and documents, or exist on its own for tasks in general. Skills belong to one project, like all other data.

```
Skill
  id: string - defined by the client; latin letters, digits and "-" only, 10 to 200 characters (^[A-Za-z0-9-]{10,200}$)
  description: string - short info about the skill; non-empty
  explanation: string - detailed info: when the skill is needed and how to apply it; non-empty
```

Every skill has a vector of its description only, stored as described in [vector.md](vector.md); the operations are in [api/skills.md](../api/skills.md).

## Edges

### Skill Usage

Links a Unit, File or Document (see [unit.md](unit.md)) to a Skill it uses.

```
SkillUsed
  type: unit | file | doc - kind of the vertex that uses the skill
```

Removing a unit, file or document removes only its `SkillUsed` edges: the skills are kept. A skill without edges is listed in `unlinkedSkills`.
