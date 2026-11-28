---
title: Text, styles, and tables
description: Search and replace text across runs, manage styles and lists, and edit tables, links, and footnotes
order: 2
module: oxml
---

`oxml` edits Word text, styles, lists, tables, bookmarks, hyperlinks, and footnotes directly in the document XML.

## Stories and ranges

`doc.story` reads the main document body as continuous Unicode text across run boundaries, and `doc.stories()` covers headers, footers, notes, and comments as well. Pass `view='original'` to inspect pre-revision text without accepting or rejecting tracked changes.

```python
doc = Document.open("draft.docx")
doc.story.find("fourteen days").replace("twenty-one days")
doc.save("edited.docx")
```

Any XML mutation makes previously captured `Range` objects stale; find the next span again after each edit.

{{< doc Story >}}

{{< doc Story.find >}}

{{< doc Story.range >}}

{{< doc Range >}}

{{< doc Range.replace >}}

{{< doc split_paragraph >}}

{{< doc join_paragraphs >}}

## Styles and numbering

`doc.styles` finds, creates, and applies paragraph, character, and table styles without stripping direct formatting. `doc.numbering` creates multilevel list definitions; reuse a `NumberingInstance` to continue a list or call `restart` to reset numbering.

{{< doc Styles >}}

{{< doc Styles.find >}}

{{< doc Styles.add >}}

{{< doc Style.apply >}}

{{< doc Numbering >}}

{{< doc Numbering.add >}}

{{< doc NumberingInstance.apply >}}

{{< doc NumberingInstance.restart >}}

{{< doc Level >}}

## Tables

`Table.add` inserts a rectangular table with column widths in positive integer twips. Wrap any live `w:tbl` element in `Table(element)` to inspect cells or insert and delete rows and columns.

{{< doc Table >}}

{{< doc Table.add >}}

{{< doc Table.insert_row >}}

{{< doc Table.delete_row >}}

{{< doc Table.insert_column >}}

{{< doc Table.delete_column >}}

{{< doc Table.cells >}}

## Bookmarks, hyperlinks, and footnotes

Access these collections through `doc.bookmarks`, `doc.hyperlinks`, and `doc.footnotes`. `Bookmarks.ref` and `Bookmark.ref` emit detached Word `REF` fields, `Hyperlinks.link` builds a detached `w:hyperlink` (allocating one relationship per external URL), and `field` constructs arbitrary dirty Word simple fields.

{{< doc Bookmarks >}}

{{< doc Bookmarks.add >}}

{{< doc Bookmarks.find >}}

{{< doc Bookmarks.ref >}}

{{< doc Bookmark.ref >}}

{{< doc Bookmark.remove >}}

{{< doc Hyperlinks >}}

{{< doc Hyperlinks.add >}}

{{< doc Hyperlinks.link >}}

{{< doc Hyperlink.remove >}}

{{< doc Footnotes >}}

{{< doc Footnotes.add >}}

{{< doc Footnotes.create >}}

{{< doc Footnote.delete >}}

{{< doc field >}}

## Helpers

{{< doc bookmark_name >}}
