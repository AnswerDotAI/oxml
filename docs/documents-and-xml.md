---
title: Documents and XML
description: Open, build, validate, and edit WordprocessingML packages, parts, and XML trees
order: 1
module: oxml
---

`oxml` creates, edits, validates, and saves Word `.docx` files from Python without .NET or Microsoft Office. Unchanged saves return the original package bytes verbatim, and edited saves preserve untouched package parts.

## Opening and saving

Use `Document.open`, `Document.from_bytes`, or `Document.new` to load or start a Word document. Call `save` to write atomically to disk, `bytes` to serialize in memory, and `validate` to check the package against Open XML schema rules.

```python
doc = Document.new()
body = next(doc.main.xml.elements(w.Body))
p = body(e.p(e.r(e.t("Hello, Word."))))
p(e.pPr(e.jc(val="center")))
doc.save("hello.docx")
```

{{< doc Document >}}

{{< doc Document.open >}}

{{< doc Document.new >}}

{{< doc Document.from_bytes >}}

{{< doc Document.save >}}

{{< doc Document.bytes >}}

{{< doc Document.validate >}}

## Package parts and settings

`doc.main` is the main document `Part`, `doc.properties` maps core metadata (`title`, `creator`, `lastModifiedBy`, `created`), and `doc.settings` exposes flat Word settings (`updateFields`, `defaultTabStop`, and `.root` for complex XML). Use `part`, `add_part`, and `set_custom_xml` to inspect or add related parts, and `part.add_image` to embed images and build drawing XML.

{{< doc Document.part >}}

{{< doc Document.add_part >}}

{{< doc Document.set_custom_xml >}}

{{< doc Package >}}

{{< doc Part >}}

{{< doc Part.add_image >}}

## Building and editing XML

`e` is an `E('w')` factory that builds detached WordprocessingML `XML` expressions (`e.p(...)`, `e.tcW(type='dxa', w=2400)`). Calling a live `Element` such as `body(e.p(...))` attaches the expression in schema order and returns the new live element. Pass `index=n` to insert at an exact child position.

Configure other namespaces with `E('a')` or `E(ns=bindings)`. Use typed Open XML classes from `w` (or `namespaces`) with `Tree.elements` and `Tree.count` to query and update live elements directly.

{{< doc E >}}

{{< doc XML >}}

{{< doc e >}}

{{< doc Tree >}}

{{< doc Tree.elements >}}

{{< doc Tree.count >}}

{{< doc Tree.validate >}}

{{< doc Element >}}

{{< doc Element.elements >}}

{{< doc Element.child >}}

{{< doc Element.reorder >}}

{{< doc Element.replace >}}

{{< doc Element.copy_to >}}

{{< doc Element.move_to >}}

{{< doc Element.delete >}}

## Units

WordprocessingML attributes expect integer twips, half-points, eighth-points, or English metric units (EMUs).

{{< doc twips >}}

{{< doc half_points >}}

{{< doc eighth_points >}}

{{< doc emu >}}
