---
title: Comments, revisions, and comparison
description: Manage comment threads, track and resolve revisions, compare documents, and import content
order: 3
module: oxml
---

`oxml` manages review threads, tracked text and formatting changes, document redlines, and cross-document content imports.

## Comments

`doc.comments` anchors plain-text comments to ranges in the main document, supports nested replies and resolution metadata, and deletes individual reply subtrees or entire threads.

```python
doc = Document.open("draft.docx")
c = doc.comments.add(doc.story.find("fourteen days"), "Extend this period.", "Reviewer")
c.reply("Agreed.", "Drafter")
c.resolve()
doc.save("commented.docx")
```

{{< doc Comments >}}

{{< doc Comments.add >}}

{{< doc Comment >}}

{{< doc Comment.reply >}}

{{< doc Comment.resolve >}}

{{< doc Comment.delete >}}

{{< doc Comment.delete_thread >}}

## Tracked changes

`doc.revisions` records text replacements, paragraph splits and joins, and direct formatting changes as Word tracked changes. Iterate over `doc.revisions` to accept or reject individual `Revision` entries, or call `accept_all` / `reject_all` for the whole story. Bulk operations refuse unsupported revision families rather than silently skipping them.

```python
doc = Document.open("draft.docx")
doc.revisions.replace(doc.story.find("fourteen days"), "twenty-one days", author="Drafter")
doc.save("redlined.docx")
```

{{< doc Revisions >}}

{{< doc Revisions.replace >}}

{{< doc Revisions.format >}}

{{< doc Revisions.accept_all >}}

{{< doc Revisions.reject_all >}}

{{< doc Revision >}}

{{< doc Revision.accept >}}

{{< doc Revision.reject >}}

## Comparing and importing documents

`compare` produces a new document containing tracked text and direct-formatting differences between two documents without modifying either input. `import_content` copies selected paragraphs and tables into another document along with their styles, numbering, images, hyperlinks, and complete bookmark ranges.

```python
redline = compare(Document.open("original.docx"), Document.open("revised.docx"), author="Reviewer")
redline.save("comparison.docx")
```

{{< doc compare >}}

{{< doc import_content >}}
