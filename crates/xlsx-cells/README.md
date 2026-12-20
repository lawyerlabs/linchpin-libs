# XLSX cell reader

Reads bounded XLSX bytes using the workspace's pinned `office_oxide` crate.
Returns sheets and typed cells with zero-based absolute coordinates. Formula
text and its cached value remain separate; cached values are not recalculated
or verified. Source style indices are reported; only date-like classification
is interpreted, not full formatting.

This is a **cell reader**, not a complete workbook extractor. Every successful
result has `unassessed_content = true`: non-cell content and formatting are
not fully assessed. A caller must surface that limitation and must not claim
complete workbook coverage. Unsupported sheet kinds, identifiable rich cell
content, missing cached formula values, and detected damaged or incomplete
input return an error. A date-styled number is returned as a floating-point
serial, with the workbook's 1900/1904 date-system flag; it is not converted
to a date. The style can also represent a time or duration, and style
classification follows the underlying reader. Recognized explicit ISO date
cells are rejected because their original time-zone offset may be lost.

The underlying reader does not preserve every source cell type. A bounded
second pass checks source cell types and rejects explicit date cells, malformed
Boolean and numeric values, invalid shared-string indices, and ambiguous
worksheet paths. It also rejects some valid XML constructs it cannot compare
reliably with the underlying reader. This is not a complete validation of
typed cells or evidence that the reader is qualified for production ingestion.

The reader limits input, workbook cells and output text in addition to
per-document archive and memory limits. Only XLSX is supported; XLS, XLSB,
ODS and macro-enabled workbooks need separate qualification. See
`ATTRIBUTION.md` for the dependency and synthetic test provenance.
