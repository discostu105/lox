# D140: Renaming pages from source

Status: accepted (2026-12-06)

## Context

A page title is authoritative in source ([D28](0028-page-statement.md)), but only Loxone Config could
rename a page. Renaming one meant a GUI session, a download and a source edit in step, or the next compile
moved every block of the page to wherever the old title still pointed. Renames that pass a title on are
common: a room is split, and the new page takes the old name.

## Decision

`page "New" (was: "Old")` renames the page titled `Old` to `New`.

- **Simultaneous.** All renames resolve against the base's titles before any is written. One page may take
  the title another gives up in the same compile (`"EG Küche"` → `"EG Büro"`, `"EG Küche Neu"` →
  `"EG Küche"`).
- **Identity in the lock** (v11 `page_renames`, new title → page UUID). Without it, the base after the
  push cannot be told from the one before when two titles trade places. With it:
  - a base whose page still has the old title gets the new one again, so the compile → push → download
    window is a fixpoint;
  - a base that already has the new title is left as it is;
  - a page titled neither way was renamed in Loxone Config, and the compile is refused.
- **Refused rather than guessed:** several pages titled `Old`, a page that keeps the title `New`, two
  renames from one title, and one title renamed from two.
- **No old title and no pin** is not an error. `page` then resolves `New` the usual way: the page is
  renamed already, or `room:` creates it, or the missing title is the D28 error.
- **Blocks follow the UUID.** The rename runs before placement, so blocks pinned to the page stay on it and
  new blocks find it under the new title. A page the source created keeps its UUID through the rename.
- **Only `Title=` changes.** Loxone Config also stamps `LtE=` (last edit) on a rename. The compiler leaves
  it out, as for created pages: a timestamp would break byte-identical recompiles, and a page loads
  without it. Nothing else names a page by its title: rooms, categories, rights and the app catalogue
  use UUIDs.
- **Ownership ends with the argument.** Dropping `was:` releases the lock entry and rewrites nothing. Once
  the base carries the new title, the page simply has it. Before the push, the new title names no page
  and the D28 error says so.

## Rejected

- **A lock-only rename keyed by UUID** (`page "New" (uuid: "…")`): the UUID means nothing in a review,
  and the old title does.
- **Renaming by title alone, without a pin**: after the push a swap looks the same as before it, so the
  compile would rename the pages back.
- **Writing `LtE=`** with the compile time: every compile would change the file.
