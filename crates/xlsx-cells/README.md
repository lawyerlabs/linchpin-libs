# XLSX cell reader

Reads bounded XLSX bytes using the workspace's pinned `office_oxide` crate.
Returns sheets and typed cells with zero-based absolute coordinates. Formula
text and its cached value remain separate; cached values are not recalculated
or verified. Source style indices are reported but formatting is not interpreted.

This is a **cell reader**, not a complete workbook extractor. Every successful
result has `unassessed_content = true`: non-cell content and formatting are
not fully assessed. A caller must surface that limitation and must not claim
complete workbook coverage. Unsupported sheet kinds, identifiable rich cell
content, missing cached formula values, and damaged or incomplete input return
an error. Date cells and numbers recognized as date-styled are rejected because the underlying
reader may discard an original time-zone offset; date support requires a
qualified source-preserving representation.

The reader limits input, workbook cells and output text in addition to
per-document archive and memory limits. Only XLSX is supported; XLS, XLSB,
ODS and macro-enabled workbooks need separate qualification. See
`ATTRIBUTION.md` for the dependency and synthetic test provenance.
