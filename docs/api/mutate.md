# Graph Mutation

Part of the [specification](../specs.md). The entities are defined in [unit.md](../domains/unit.md).

For operations creating and updating nodes, documents, or files, a vector is calculated from the provided data as defined in [embedding.md](../embedding.md).

```
>>> POST /api/mutate
{
  ops: [{
    opid:string - tmp identifier to link the created units
    op: [one_of_below],
    ...props...
  }]
}
<<< 200
{   ops: [{opid,id?}] }
<<< 206
{ ops: [{opid,id?}], err:[{opid,msg}]}
-----
id - the id of the created, updated, replaced or removed vertex; link* and unlink* ops return no id

Ops run in two passes inside one transaction: first every `create_unit` op in input order, then every other op in input order. So a `unitOpid` may refer to a `create_unit` anywhere in the batch. The `ops` and `err` lists are reported in input order.

### ops Structures 
create_unit - {description,bound}
update_unit - {id,description?,bound?}
replace_file - {id,responsibility,bound}
replace_doc - {id,summary}
link_file_to_unit|unlink_file_to_unit - {unitId?,unitOpid?,fileId} - unitOpid if unitId unknown
link_doc_to_unit|unlink_doc_to_unit - {unitId?,unitOpid?,docId} - unitOpid if unitId unknown
link_file_to_file - {sourceFileId,targetFileId,summary} - replace or create
unlink_file_to_file - {sourceFileId,targetFileId}
link_units|unlink_units - {unitId?,unitOpid?,childs:[unitId|unitOpid]} - makes each child a child unit of the given unit, or removes that link; a childs entry equal to the opid of a create_unit in the batch means the unit it created, otherwise it is a unit id
link_skill|unlink_skill - {skillId,type,targetId?,unitOpid?} - type is unit|file|doc; targetId is the id of the unit, file or doc; unitOpid (only with type unit) if the unit id is unknown
remove_file - {id} - also removes all its edges: contains, relatesTo (both directions) and SkillUsed
remove_doc - {id} - also removes its contains and SkillUsed edges
remove_unit - {id} - remove unit and related docs and files and keep only files or docs which contains in another unit. Removed files lose all their relatesTo edges (both directions), as in remove_file. Removed units, files and docs lose their SkillUsed edges. Child units of a removed unit are kept and lose their parent.
```

`link_units` rules: a unit has one parent, so linking a child that already has a parent moves it; children that are not listed keep their parent. The op fails, and links no child at all, if `childs` is empty, if the parent or a child does not exist, if a unitOpid refers to a failed create_unit, or if a link would make a cycle (a unit as its own parent or ancestor). Linking an existing pair again changes nothing. `unlink_units` also fails if `childs` is empty or a unitOpid does not resolve; unlinking a link that does not exist (including an unknown child id) changes nothing and does not fail.

`link_skill` fails if the skill or the target does not exist; linking an existing pair again changes nothing. `unlink_skill` of a link that does not exist changes nothing and does not fail. Ops never create or remove skills: that is done only through the [skill endpoints](skills.md), and no op removes a skill.
