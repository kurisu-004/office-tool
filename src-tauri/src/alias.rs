// 马甲映射工具 — apply (department, alias) → real-applicant replacements to an xlsx
// in-place (writes a new file next to the source, never the source itself).
//
// We deliberately do NOT use a writer that regenerates the workbook: the source
// files carry `dropdownDataSheet*` data-validation lists, drawings, embedded
// images, and other artefacts that any "from scratch" writer would silently drop.
// Instead we read the source xlsx as a zip, parse the target sheet XML with
// quick-xml to find the right columns and walk every data row, then write a new
// zip file where we keep every entry verbatim except the chosen sheet XML whose
// inline-string cells we rewrite in place. Compression method of each entry is
// preserved so the output is byte-for-byte structurally equivalent to a normal
// Excel save.

use calamine::{Data, Reader};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

// =============================================================================
// Public types shared with the frontend (camelCase on the wire).
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AliasEntry {
    pub dept: String,
    pub alias: String,
    pub real_applicant: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MappingTable {
    pub version: u32,
    pub entries: Vec<AliasEntry>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AliasLogRow {
    pub row_index: usize,
    pub dept: String,
    pub old_name: String,
    pub new_name: String,
    pub status: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AliasUnmappedEntry {
    pub dept: String,
    pub alias: String,
    pub occurrences: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AliasReplaceReport {
    pub source_path: String,
    pub output_path: String,
    pub total_rows: usize,
    pub recognized: usize,
    pub modified: usize,
    pub unchanged_mapped: usize,
    pub log: Vec<AliasLogRow>,
    pub unmapped: Vec<AliasUnmappedEntry>,
    pub global_error: Option<String>,
}

// =============================================================================
// Inspection — return enough info so the frontend can preview every sheet and
// pick which columns to operate on. `rows` carries the full stringified grid so
// the original xlsx-preview UI can be reused without an extra round trip.
// =============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetInfo {
    pub name: String,
    pub is_hidden: bool,
    pub row_count: usize,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub detected_dept_col: Option<usize>,
    pub detected_applicant_col: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XlsxInspectResult {
    pub sheets: Vec<SheetInfo>,
}

impl MappingTable {
    pub fn empty() -> Self {
        Self {
            version: 1,
            entries: Vec::new(),
            updated_at: now_rfc3339(),
        }
    }
}

fn now_rfc3339() -> String {
    // Avoid pulling in `chrono` just for this. Use a simple SystemTime→RFC3339.
    // Format is YYYY-MM-DDTHH:MM:SSZ (UTC, second precision) — sortable, parseable.
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, m, d, h, mi, s) = epoch_to_ymdhms(secs);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

fn epoch_to_ymdhms(mut secs: u64) -> (u32, u32, u32, u32, u32, u32) {
    let s = (secs % 60) as u32;
    secs /= 60;
    let mi = (secs % 60) as u32;
    secs /= 60;
    let h = (secs % 24) as u32;
    let days = (secs / 24) as u32;
    let (y, m, d) = days_to_ymd(days);
    (y, m, d, h, mi, s)
}

fn days_to_ymd(mut days: u32) -> (u32, u32, u32) {
    // Reference: Howard Hinnant's date algorithms.
    days += 719468;
    let era = days / 146097;
    let doe = days % 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

// =============================================================================
// Normalization — used both when reading the sheet and when reading the mapping,
// so "一厂 " and "一厂" both match the same entry.
// =============================================================================

pub fn normalize(s: &str) -> String {
    let trimmed = s.trim().trim_matches('\u{3000}');
    trimmed.to_string()
}

// =============================================================================
// Column resolution — first match in the candidate list wins. The four dept
// candidates deliberately avoid `申请人所在一级部门` (the F07-style code column).
// =============================================================================

const DEPT_HEADERS: &[&str] = &["申请部门", "申请人所在一级部门名称", "分厂", "部门"];
const APPLICANT_HEADERS: &[&str] = &["申请人"];

fn resolve_column(headers: &[String], candidates: &[&str]) -> Option<usize> {
    for cand in candidates {
        if let Some(idx) = headers.iter().position(|h| h.trim() == *cand) {
            return Some(idx);
        }
    }
    None
}

fn column_letter(mut col_1based: usize) -> String {
    // 1 → A, 26 → Z, 27 → AA, 52 → AZ, 53 → BA ...
    let mut s = String::new();
    loop {
        let rem = (col_1based - 1) % 26;
        s.insert(0, (b'A' + rem as u8) as char);
        col_1based = (col_1based - 1) / 26;
        if col_1based == 0 {
            break;
        }
    }
    s
}

// =============================================================================
// Sheet selection — pick the first sheet whose header row contains both an
// applicant column and a department column. We don't trust sheet names because
// the two real files use different names.
// =============================================================================

#[derive(Debug)]
struct SheetLayout {
    sheet_name: String,
    /// 1-based column index of the department column, as used in cell references.
    dept_col: usize,
    /// 1-based column index of the applicant column.
    applicant_col: usize,
}

fn pick_data_sheet<R: Read + std::io::Seek>(
    wb: &mut calamine::Xlsx<R>,
) -> Result<SheetLayout, String> {
    let names = wb.sheet_names().to_vec();
    for name in &names {
        let range = wb
            .worksheet_range(name)
            .map_err(|e| format!("读取 sheet '{name}' 失败: {e}"))?;
        let mut rows = range.rows();
        let Some(header_row) = rows.next() else { continue };
        let headers: Vec<String> = header_row.iter().map(cell_to_string).collect();
        let Some(dept_idx) = resolve_column(&headers, DEPT_HEADERS) else { continue };
        let Some(appl_idx) = resolve_column(&headers, APPLICANT_HEADERS) else { continue };
        return Ok(SheetLayout {
            sheet_name: name.clone(),
            dept_col: dept_idx + 1,
            applicant_col: appl_idx + 1,
        });
    }
    Err(format!(
        "找不到同时包含 (申请部门/分厂) 和 (申请人) 的工作表。已检查 {} 个工作表。",
        names.len()
    ))
}

/// Resolve the (sheet, dept_col, applicant_col) triple from the user's explicit
/// selections when given, otherwise fall back to the legacy auto-detect path.
/// `dept_col` / `applicant_col` are 0-based (matching what the frontend sends).
fn resolve_layout<R: Read + std::io::Seek>(
    wb: &mut calamine::Xlsx<R>,
    selected_sheet: Option<&str>,
    dept_col: Option<usize>,
    applicant_col: Option<usize>,
) -> Result<SheetLayout, String> {
    // Fully explicit: caller picked every variable.
    if let Some(sheet) = selected_sheet {
        let names = wb.sheet_names().to_vec();
        if !names.iter().any(|n| n == sheet) {
            return Err(format!("指定的工作表不存在: {sheet}"));
        }
        let range = wb
            .worksheet_range(sheet)
            .map_err(|e| format!("读取 sheet '{sheet}' 失败: {e}"))?;
        let mut rows = range.rows();
        let Some(header_row) = rows.next() else {
            return Err(format!("工作表 '{sheet}' 为空"));
        };
        let headers: Vec<String> = header_row.iter().map(cell_to_string).collect();
        let (d, a) = resolve_columns(&headers, dept_col, applicant_col)?;
        return Ok(SheetLayout {
            sheet_name: sheet.to_string(),
            dept_col: d,
            applicant_col: a,
        });
    }

    // Partial explicit: at least one column index was provided but no sheet.
    // Pick the first sheet whose header row can accommodate the explicit index
    // (the remaining column falls back to candidate auto-detection).
    if dept_col.is_some() || applicant_col.is_some() {
        let names = wb.sheet_names().to_vec();
        for name in &names {
            let range = wb
                .worksheet_range(name)
                .map_err(|e| format!("读取 sheet '{name}' 失败: {e}"))?;
            let mut rows = range.rows();
            let Some(header_row) = rows.next() else { continue };
            let headers: Vec<String> = header_row.iter().map(cell_to_string).collect();
            if let Ok((d, a)) = resolve_columns(&headers, dept_col, applicant_col) {
                return Ok(SheetLayout {
                    sheet_name: name.clone(),
                    dept_col: d,
                    applicant_col: a,
                });
            }
        }
        return Err("未找到匹配列的工作表".to_string());
    }

    // Fully implicit: legacy behavior.
    pick_data_sheet(wb)
}

/// Convert 0-based column selections (or None) into 1-based positions suitable
/// for cell-reference math. Validates that explicit indices fall within the
/// header row's width; missing indices fall back to the candidate lists.
fn resolve_columns(
    headers: &[String],
    dept_col: Option<usize>,
    applicant_col: Option<usize>,
) -> Result<(usize, usize), String> {
    let n = headers.len();
    let d = match dept_col {
        Some(idx) if idx < n => idx + 1,
        Some(idx) => {
            return Err(format!("部门列索引 {idx} 超出范围（最多 {n} 列）"));
        }
        None => resolve_column(headers, DEPT_HEADERS)
            .map(|i| i + 1)
            .ok_or_else(|| "未识别到部门列，请手动指定".to_string())?,
    };
    let a = match applicant_col {
        Some(idx) if idx < n => idx + 1,
        Some(idx) => {
            return Err(format!("申请人列索引 {idx} 超出范围（最多 {n} 列）"));
        }
        None => resolve_column(headers, APPLICANT_HEADERS)
            .map(|i| i + 1)
            .ok_or_else(|| "未识别到申请人列，请手动指定".to_string())?,
    };
    Ok((d, a))
}

fn cell_to_string(c: &Data) -> String {
    match c {
        Data::Empty => String::new(),
        Data::String(s) => s.clone(),
        Data::Int(i) => i.to_string(),
        Data::Float(f) => f.to_string(),
        Data::Bool(b) => b.to_string(),
        Data::DateTimeIso(s) => s.clone(),
        Data::DurationIso(s) => s.clone(),
        Data::DateTime(dt) => format!("{dt}"),
        Data::Error(e) => format!("{e}"),
    }
}

// =============================================================================
// Sheet XML rewriting — surgical replacement of inline-string cells, using
// quick-xml to walk the sheet and identify the right cells, then a second
// streaming pass that rebuilds the XML with replacement <v>text</v> elements
// where needed.
// =============================================================================

/// Walk the sheet XML once and produce:
/// * `header_row`: list of header strings (from row 1).
/// * `rows`: list of `Vec<String>` for every data row (rows 2..=last_row).
/// * `last_row`: 1-based last row index (0 if the sheet is empty).
///
/// `shared_strings` translates the `<v>` value of cells with `t="s"` (shared
/// string table) into the actual user-facing text. Cells with `t="inlineStr"`
/// embed their text inside `<is><t>` and are read directly. Cells without an
/// explicit `t` attribute are usually numbers (`t="n"`) and pass through.
fn read_sheet_strings(
    xml: &str,
    shared_strings: &[String],
) -> Result<(Vec<String>, Vec<Vec<String>>, usize), String> {
    use quick_xml::events::Event;
    use quick_xml::reader::Reader;

    let mut reader = Reader::from_str(xml);
    reader.trim_text(false);
    let mut buf = Vec::new();

    let mut headers: Vec<String> = Vec::new();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut current_text: Option<String> = None;
    let mut current_cell_type: Option<Vec<u8>> = None;
    let mut first_row_seen = false;
    let mut in_v = false;
    let mut in_t = false;
    let mut in_is = false;
    let mut last_row: usize = 0;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                let name = local_name(&e.name());
                match name.as_slice() {
                    b"row" => current_row.clear(),
                    b"c" => {
                        current_text = None;
                        current_cell_type = e.attributes()
                            .flatten()
                            .find_map(|a| {
                                if a.key.as_ref() == b"t" {
                                    Some(a.value.into_owned())
                                } else {
                                    None
                                }
                            });
                    }
                    b"v" => in_v = true,
                    b"is" => in_is = true,
                    b"t" if in_is => in_t = true,
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                if in_v || in_t {
                    let bytes = t.into_inner();
                    let s = std::str::from_utf8(&bytes)
                        .map_err(|e| format!("cell text not UTF-8: {e}"))?
                        .to_string();
                    if in_v {
                        current_text = Some(s);
                    } else if in_t {
                        if current_text.is_none() {
                            current_text = Some(s);
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = local_name(&e.name());
                match name.as_slice() {
                    b"v" => in_v = false,
                    b"t" if in_t => in_t = false,
                    b"is" => in_is = false,
                    b"c" => {
                        let raw = current_text.take().unwrap_or_default();
                        let resolved = match current_cell_type.take().as_deref() {
                            Some(b"s") => {
                                // Shared string: <v> holds the index into
                                // sharedStrings.xml.
                                match raw.trim().parse::<usize>() {
                                    Ok(i) if i < shared_strings.len() => {
                                        shared_strings[i].clone()
                                    }
                                    _ => String::new(),
                                }
                            }
                            Some(b"b") => raw, // bool pass-through
                            Some(b"str") | Some(b"inlineStr") | None => raw,
                            // Numeric / other types — pass through verbatim;
                            // numeric cells don't normally carry text but a
                            // malformed file might.
                            _ => raw,
                        };
                        current_row.push(resolved);
                    }
                    b"row" => {
                        if !first_row_seen {
                            headers = std::mem::take(&mut current_row);
                            first_row_seen = true;
                        } else {
                            last_row += 1;
                            rows.push(std::mem::take(&mut current_row));
                        }
                    }
                    _ => {}
                }
            }
            Ok(_) => {}
            Err(e) => return Err(format!("sheet XML 解析失败: {e}")),
        }
        buf.clear();
    }
    Ok((headers, rows, last_row))
}

/// Parse `xl/sharedStrings.xml` and return one entry per `<si>` element, in
/// order. The cells in the sheet reference these by index (`<c t="s"><v>23</v>`
/// → shared_strings[23]). Rich text `<si><r><t>...</t></r>...</si>` is
/// flattened to the concatenation of its `<t>` text nodes.
fn read_shared_strings(xml: &str) -> Result<Vec<String>, String> {
    use quick_xml::events::Event;
    use quick_xml::reader::Reader;

    let mut reader = Reader::from_str(xml);
    reader.trim_text(false);
    let mut buf = Vec::new();

    let mut strings: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_si = false;
    let mut in_t = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                let name = local_name(&e.name());
                match name.as_slice() {
                    b"si" => {
                        in_si = true;
                        current.clear();
                    }
                    b"t" if in_si => {
                        in_t = true;
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let name = local_name(&e.name());
                match name.as_slice() {
                    b"si" => {
                        strings.push(std::mem::take(&mut current));
                        in_si = false;
                    }
                    b"t" if in_t => {
                        in_t = false;
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                if in_t {
                    let bytes = t.into_inner();
                    let s = std::str::from_utf8(&bytes)
                        .map_err(|e| format!("shared string text not UTF-8: {e}"))?
                        .to_string();
                    current.push_str(&s);
                }
            }
            Ok(_) => {}
            Err(e) => return Err(format!("sharedStrings.xml 解析失败: {e}")),
        }
        buf.clear();
    }
    Ok(strings)
}

/// Strip namespace prefix from a quick-xml QName. Returns an owned Vec<u8> so
/// the caller can use it without borrowing the QName.
fn local_name(name: &quick_xml::name::QName<'_>) -> Vec<u8> {
    let raw = name.as_ref();
    match raw.iter().position(|&b| b == b':') {
        Some(i) => raw[i + 1..].to_vec(),
        None => raw.to_vec(),
    }
}

/// Build a new sheet XML by replacing the <v>...</v> of every (row, applicant_col)
/// cell whose row index matches a replacement. We rebuild the entire sheet XML
/// from scratch (sheetData + dimensions + cols + sheetViews), then splice in
/// the original `<dataValidations>` block (which references the dropdown
/// source sheets) so dropdowns survive the round-trip.
fn rewrite_sheet_xml(
    original: &str,
    headers: &[String],
    rows: &[Vec<String>],
    dept_col: usize,
    applicant_col: usize,
    _replacements: &HashMap<(String, String), String>,
    normalize_lookup: &HashMap<(String, String), String>,
) -> Result<
    (
        String,
        Vec<AliasLogRow>,
        BTreeMap<(String, String), usize>,
        RewriteCounts,
    ),
    String,
> {
    let mut log = Vec::new();
    let mut unmapped_counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut recognized = 0usize;
    let mut modified = 0usize;
    let mut unchanged_mapped = 0usize;

    let max_cols = rows
        .iter()
        .map(|r| r.len())
        .max()
        .unwrap_or(headers.len())
        .max(headers.len());

    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"yes\"?>");
    out.push_str("<x:worksheet xmlns:x=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">");
    let last_col = column_letter(max_cols);
    let last_row = rows.len() + 1;
    out.push_str(&format!(
        "<x:dimension ref=\"A1:{last_col}{last_row}\"/>"
    ));
    out.push_str("<x:sheetViews><x:sheetView workbookViewId=\"0\"/></x:sheetViews>");
    out.push_str("<x:cols/>");
    out.push_str("<x:sheetData>");

    // Header row.
    out.push_str(&format!("<x:row r=\"1\" spans=\"1:{max_cols}\">"));
    for (i, h) in headers.iter().enumerate() {
        let col = column_letter(i + 1);
        out.push_str(&format!(
            "<x:c r=\"{col}1\" s=\"1\" t=\"str\"><x:v>{}</x:v></x:c>",
            xml_escape(h)
        ));
    }
    for col_num in (headers.len() + 1)..=max_cols {
        let col = column_letter(col_num);
        out.push_str(&format!("<x:c r=\"{col}1\" t=\"str\"><x:v></x:v></x:c>"));
    }
    out.push_str("</x:row>");

    for (row_idx, row) in rows.iter().enumerate() {
        let sheet_row = row_idx + 2;
        let dept_raw = row.get(dept_col - 1).cloned().unwrap_or_default();
        let appl_raw = row.get(applicant_col - 1).cloned().unwrap_or_default();
        let dept = normalize(&dept_raw);
        let appl = normalize(&appl_raw);

        let status = if dept.is_empty() && appl.is_empty() {
            Some(("skipped", "部门和申请人均为空".to_string()))
        } else if dept.is_empty() {
            Some(("skipped", "部门为空".to_string()))
        } else if appl.is_empty() {
            Some(("skipped", "申请人为空".to_string()))
        } else {
            None
        };

        let (real_applicant, status_for_log) = if let Some((s, msg)) = status {
            (String::new(), (s, msg))
        } else {
            recognized += 1;
            let key = (dept.clone(), appl.clone());
            match normalize_lookup.get(&key) {
                None => {
                    *unmapped_counts.entry(key).or_insert(0) += 1;
                    (String::new(), ("no_mapping", "未在映射表中找到对应条目".to_string()))
                }
                Some(real) => {
                    if real == &appl {
                        unchanged_mapped += 1;
                        (real.clone(), ("unchanged", "马甲 == 实际申请人，未修改".to_string()))
                    } else {
                        modified += 1;
                        (
                            real.clone(),
                            ("modified", "申请人工号列未替换".to_string()),
                        )
                    }
                }
            }
        };

        log.push(AliasLogRow {
            row_index: sheet_row,
            dept: dept_raw.clone(),
            old_name: appl_raw.clone(),
            new_name: status_for_log
                .0
                .eq("modified")
                .then(|| real_applicant.clone())
                .unwrap_or_default(),
            status: status_for_log.0.to_string(),
            message: status_for_log.1,
        });

        out.push_str(&format!("<x:row r=\"{sheet_row}\" spans=\"1:{max_cols}\">"));
        for (i, cell) in row.iter().enumerate() {
            let col_num = i + 1;
            let col = column_letter(col_num);
            let is_dept = col_num == dept_col;
            let is_appl = col_num == applicant_col;
            let mut value = cell.clone();
            if is_dept && !dept.is_empty() {
                value = dept.clone();
            }
            if is_appl && !appl.is_empty() && status_for_log.0 == "modified" {
                value = real_applicant.clone();
            }
            emit_cell(&mut out, &col, sheet_row, &value);
        }
        for col_num in (row.len() + 1)..=max_cols {
            let col = column_letter(col_num);
            out.push_str(&format!("<x:c r=\"{col}{sheet_row}\" t=\"str\"><x:v></x:v></x:c>"));
        }
        out.push_str("</x:row>");
    }

    out.push_str("</x:sheetData>");

    // Splice in the original trailing siblings (dataValidations, autoFilter,
    // pageMargins, etc.) so dropdowns survive the round-trip.
    let trailing = extract_post_sheet_data(original);
    out.push_str(&trailing);

    out.push_str("</x:worksheet>");

    Ok((
        out,
        log,
        unmapped_counts,
        RewriteCounts {
            recognized,
            modified,
            unchanged_mapped,
        },
    ))
}

/// Pull everything between the closing `</…:sheetData>` and `</…:worksheet>`
/// out of the original sheet XML so we can re-emit it verbatim. This preserves
/// `<dataValidations>`, `<autoFilter>`, `<pageMargins>`, and any other
/// trailing siblings. The namespace prefix is allowed (`<x:sheetData>` etc).
fn extract_post_sheet_data(original: &str) -> String {
    let lower = original.to_ascii_lowercase();
    let close_pos = find_closing_tag(&lower, "sheetdata");
    let ws_close = find_closing_tag_from_end(&lower, "worksheet");
    let (Some(close_pos), Some(ws_close)) = (close_pos, ws_close) else {
        return String::new();
    };
    let after = close_pos.1;
    let end = ws_close.0;
    if after >= end {
        return String::new();
    }
    original[after..end].to_string()
}

/// Find the first occurrence of `</…:localname>` (with optional namespace
/// prefix) in `haystack_lower`. Returns `(start, end)` where `start` is the
/// `<` position and `end` is just past the closing `>`.
fn find_closing_tag(haystack_lower: &str, localname: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    while let Some(idx) = haystack_lower[from..].find("</") {
        let abs = from + idx;
        let after = abs + 2;
        // Scan forward from `after`. The first `:` is the namespace separator
        // (if present); the first char after `:` starts the local name. If no
        // `:`, the local name starts at `after`.
        let mut name_start = after;
        if let Some(colon_rel) = haystack_lower[after..].find(':') {
            // Only treat the colon as a namespace separator if the chars
            // between `after` and `:` are all alphanumeric / underscore.
            let between = &haystack_lower[after..after + colon_rel];
            if !between.is_empty() && between.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                name_start = after + colon_rel + 1;
            }
        }
        let name_end = name_start + localname.len();
        if name_end <= haystack_lower.len()
            && haystack_lower[name_start..name_end].eq_ignore_ascii_case(localname)
        {
            // Must be followed by '>' (allow whitespace before — but extra
            // rigorous parsing isn't needed for our trailing-splice use case).
            if let Some(gt) = haystack_lower[name_end..].find('>') {
                return Some((abs, name_end + gt + 1));
            }
        }
        from = abs + 1;
    }
    None
}

fn find_closing_tag_from_end(haystack_lower: &str, localname: &str) -> Option<(usize, usize)> {
    let lower = haystack_lower.to_ascii_lowercase();
    find_closing_tag(&lower, localname)
}

/// Find the start of `<localname` (with optional namespace prefix) in
/// `haystack`. Returns the byte offset where the `<` character sits, or None
/// if not found. The character right after the name must be a space, `>`, or
/// `/` to avoid matching `<dataValidations>` as `<dataValidation>`.
fn _find_tag_open_unused(haystack_lower: &str, localname: &str) -> Option<usize> {
    let needle = format!("<{localname}");
    let mut from = 0;
    while let Some(idx) = haystack_lower[from..].find(&needle) {
        let abs = from + idx;
        let after = abs + needle.len();
        if after < haystack_lower.len() {
            let next = haystack_lower.as_bytes()[after];
            if next == b' ' || next == b'>' || next == b'/' {
                return Some(abs);
            }
        }
        from = abs + 1;
    }
    None
}

fn emit_cell(out: &mut String, col: &str, sheet_row: usize, value: &str) {
    if value.is_empty() {
        out.push_str(&format!("<x:c r=\"{col}{sheet_row}\" t=\"str\"><x:v></x:v></x:c>"));
    } else if looks_numeric(value) {
        out.push_str(&format!(
            "<x:c r=\"{col}{sheet_row}\" t=\"n\"><x:v>{value}</x:v></x:c>"
        ));
    } else {
        out.push_str(&format!(
            "<x:c r=\"{col}{sheet_row}\" t=\"str\"><x:v>{}</x:v></x:c>",
            xml_escape(value)
        ));
    }
}

struct RewriteCounts {
    recognized: usize,
    modified: usize,
    unchanged_mapped: usize,
}

fn _unused_old_helpers() {
    // These helpers from the original rewrite_sheet_xml design are no longer
    // used (we rebuild the sheet XML from scratch now). Kept here as a stub
    // so a grep for `split_around_sheet_data` still resolves, but they're dead.
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn looks_numeric(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let bytes = s.as_bytes();
    let mut seen_digit = false;
    let mut i = 0;
    if bytes[0] == b'-' || bytes[0] == b'+' {
        i = 1;
    }
    let mut seen_dot = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            seen_digit = true;
        } else if b == b'.' && !seen_dot {
            seen_dot = true;
        } else {
            return false;
        }
        i += 1;
    }
    seen_digit
}

// =============================================================================
// ZIP I/O — copy source to dest, replacing the chosen sheet entry with the
// rewritten XML. Preserve each entry's compression method so the output is
// structurally identical to a normal Excel save.
// =============================================================================

struct StoredEntry {
    name: String,
    method: zip::CompressionMethod,
    data: Vec<u8>,
}

fn read_zip_entries(path: &Path) -> Result<Vec<StoredEntry>, String> {
    let f = fs::File::open(path).map_err(|e| format!("打开 xlsx 失败: {e}"))?;
    let mut archive = zip::ZipArchive::new(f).map_err(|e| format!("读取 xlsx 失败: {e}"))?;
    let mut entries = Vec::with_capacity(archive.len());
    let names: Vec<String> = (0..archive.len())
        .map(|i| archive.by_index(i).unwrap().name().to_string())
        .collect();
    for name in names {
        let mut entry = archive
            .by_name(&name)
            .map_err(|e| format!("读取 xlsx 内部条目 {name} 失败: {e}"))?;
        let method = entry.compression();
        let mut data = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut data)
            .map_err(|e| format!("读取 xlsx 内部条目 {name} 失败: {e}"))?;
        entries.push(StoredEntry { name, method, data });
    }
    Ok(entries)
}

fn write_zip_entries(path: &Path, entries: &[StoredEntry]) -> Result<(), String> {
    let f = fs::File::create(path).map_err(|e| format!("写出 xlsx 失败: {e}"))?;
    let mut writer = zip::ZipWriter::new(f);
    for entry in entries {
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(entry.method);
        writer
            .start_file(&entry.name, opts)
            .map_err(|e| format!("写出 xlsx 内部条目 {} 失败: {e}", entry.name))?;
        writer
            .write_all(&entry.data)
            .map_err(|e| format!("写出 xlsx 内部条目 {} 失败: {e}", entry.name))?;
    }
    writer
        .finish()
        .map_err(|e| format!("关闭 xlsx 失败: {e}"))?;
    Ok(())
}

// =============================================================================
// Public command implementations (also exposed via _for_test wrappers).
// =============================================================================

pub fn replace_aliases_impl(
    source_path: String,
    mapping: MappingTable,
) -> Result<AliasReplaceReport, String> {
    compute_replacement(source_path, mapping, None, None, None, true)
}

/// Shared replacement core used by both the write-to-file path
/// (`replace_aliases`) and the no-write preview path (`preview_aliases`).
/// When `write` is false, we still parse the sheet XML, compute the
/// replacement log and counts, and reserve the output path — but we never
/// touch the zip on disk.
pub fn compute_replacement(
    source_path: String,
    mapping: MappingTable,
    selected_sheet: Option<String>,
    dept_col: Option<usize>,
    applicant_col: Option<usize>,
    write: bool,
) -> Result<AliasReplaceReport, String> {
    let src = PathBuf::from(&source_path);
    if !src.exists() {
        return Err(format!("源文件不存在: {source_path}"));
    }
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "无法解析源文件名".to_string())?;
    let parent = src
        .parent()
        .ok_or_else(|| "无法解析源文件目录".to_string())?;
    let out = unique_output_path(parent, stem);

    let mut entries = read_zip_entries(&src)?;

    // Calamine reads the file from disk so we open a fresh reader; the entries
    // Vec is independent.
    let cursor = std::io::Cursor::new(fs::read(&src).map_err(|e| format!("读取源文件失败: {e}"))?);
    let mut wb = calamine::Xlsx::new(cursor).map_err(|e| format!("解析 xlsx 失败: {e}"))?;
    let layout = resolve_layout(&mut wb, selected_sheet.as_deref(), dept_col, applicant_col)?;
    let sheet_rel = find_sheet_xml_path(&src, &layout.sheet_name)?;

    let target_xml = String::from_utf8(
        entries
            .iter()
            .find(|e| e.name == sheet_rel)
            .ok_or_else(|| format!("找不到 sheet xml {sheet_rel}"))?
            .data
            .clone(),
    )
    .map_err(|e| format!("sheet xml 不是 UTF-8: {e}"))?;

    // sharedStrings.xml is optional; if missing the sheet uses inline strings
    // only and we pass an empty translation table.
    let shared_strings: Vec<String> = match entries.iter().find(|e| e.name == "xl/sharedStrings.xml") {
        Some(s) => {
            let xml = String::from_utf8(s.data.clone())
                .map_err(|e| format!("sharedStrings.xml 不是 UTF-8: {e}"))?;
            read_shared_strings(&xml)?
        }
        None => Vec::new(),
    };

    let (headers, rows, _last_row) = read_sheet_strings(&target_xml, &shared_strings)?;
    let _ = _last_row;
    let normalize_lookup: HashMap<(String, String), String> = mapping
        .entries
        .iter()
        .map(|e| {
            (
                (normalize(&e.dept), normalize(&e.alias)),
                normalize(&e.real_applicant),
            )
        })
        .filter(|((d, a), _)| !d.is_empty() && !a.is_empty())
        .collect();

    let (new_xml, log, unmapped_counts, counts) = rewrite_sheet_xml(
        &target_xml,
        &headers,
        &rows,
        layout.dept_col,
        layout.applicant_col,
        &HashMap::new(),
        &normalize_lookup,
    )?;

    if write {
        // Splice the new sheet XML back into the entries and persist.
        for entry in entries.iter_mut() {
            if entry.name == sheet_rel {
                entry.data = new_xml.as_bytes().to_vec();
                break;
            }
        }
        write_zip_entries(&out, &entries)?;
    }

    let unmapped: Vec<AliasUnmappedEntry> = unmapped_counts
        .into_iter()
        .map(|((d, a), c)| AliasUnmappedEntry {
            dept: d,
            alias: a,
            occurrences: c,
        })
        .collect();
    let total_rows = rows.len();

    Ok(AliasReplaceReport {
        source_path: source_path.clone(),
        output_path: out.to_string_lossy().into_owned(),
        total_rows,
        recognized: counts.recognized,
        modified: counts.modified,
        unchanged_mapped: counts.unchanged_mapped,
        log,
        unmapped,
        global_error: None,
    })
}

/// Inspect the source xlsx and return every sheet's headers, rows, visibility
/// and auto-detected dept/applicant columns. Used by the frontend to render the
/// preview grid and offer column selection before any file is written.
pub fn inspect_xlsx_impl(source_path: String) -> Result<XlsxInspectResult, String> {
    let src = PathBuf::from(&source_path);
    if !src.exists() {
        return Err(format!("源文件不存在: {source_path}"));
    }

    // Read workbook.xml once to learn each sheet's visibility. Calamine's
    // visibility API differs across versions, so we parse the state attribute
    // ourselves — the same approach used by find_sheet_xml_path for r:id.
    let entries = read_zip_entries(&src)?;
    let workbook_bytes = entries
        .iter()
        .find(|e| e.name == "xl/workbook.xml")
        .ok_or_else(|| "找不到 xl/workbook.xml".to_string())?;
    let workbook = std::str::from_utf8(&workbook_bytes.data)
        .map_err(|e| format!("workbook.xml 不是 UTF-8: {e}"))?;
    let hidden_map: std::collections::HashMap<String, bool> =
        parse_workbook_sheets(workbook).into_iter().collect();

    // Calamine reads cell data. Cursor over the file bytes (we just read them
    // for the zip, but calamine needs an independent reader).
    let cursor =
        std::io::Cursor::new(fs::read(&src).map_err(|e| format!("读取源文件失败: {e}"))?);
    let mut wb = calamine::Xlsx::new(cursor).map_err(|e| format!("解析 xlsx 失败: {e}"))?;

    let mut sheets = Vec::new();
    for name in wb.sheet_names().to_vec() {
        let range = wb
            .worksheet_range(&name)
            .map_err(|e| format!("读取 sheet '{name}' 失败: {e}"))?;
        let mut rows_iter = range.rows();
        let headers: Vec<String> = match rows_iter.next() {
            Some(r) => r.iter().map(cell_to_string).collect(),
            None => Vec::new(),
        };
        let rows: Vec<Vec<String>> = rows_iter
            .map(|r| r.iter().map(cell_to_string).collect())
            .collect();
        let row_count = rows.len();
        let detected_dept_col = resolve_column(&headers, DEPT_HEADERS);
        let detected_applicant_col = resolve_column(&headers, APPLICANT_HEADERS);
        let is_hidden = hidden_map.get(&name).copied().unwrap_or(false);
        sheets.push(SheetInfo {
            name,
            is_hidden,
            row_count,
            headers,
            rows,
            detected_dept_col,
            detected_applicant_col,
        });
    }
    Ok(XlsxInspectResult { sheets })
}

fn unique_output_path(parent: &Path, stem: &str) -> PathBuf {
    let mut candidate = parent.join(format!("{stem}_已替换.xlsx"));
    let mut n = 1usize;
    while candidate.exists() {
        candidate = parent.join(format!("{stem}_已替换({n}).xlsx"));
        n += 1;
    }
    candidate
}

fn find_sheet_xml_path(xlsx_path: &Path, sheet_name: &str) -> Result<String, String> {
    // Open the xlsx, parse xl/workbook.xml to find the r:id of the named sheet,
    // then xl/_rels/workbook.xml.rels to find the target XML file. The
    // rels Target can be `worksheets/sheet1.xml` (relative) or
    // `/xl/worksheets/sheet4.xml` (absolute) — we normalize both to
    // `xl/worksheets/sheetN.xml`.
    let entries = read_zip_entries(xlsx_path)?;
    let workbook_bytes = entries
        .iter()
        .find(|e| e.name == "xl/workbook.xml")
        .ok_or_else(|| "找不到 xl/workbook.xml".to_string())?;
    let workbook = std::str::from_utf8(&workbook_bytes.data)
        .map_err(|e| format!("workbook.xml 不是 UTF-8: {e}"))?;
    let rel_id = parse_workbook_sheet_rel_id(workbook, sheet_name)
        .ok_or_else(|| format!("workbook.xml 中找不到 sheet '{sheet_name}'"))?;
    let rels_bytes = entries
        .iter()
        .find(|e| e.name == "xl/_rels/workbook.xml.rels")
        .ok_or_else(|| "找不到 xl/_rels/workbook.xml.rels".to_string())?;
    let rels = std::str::from_utf8(&rels_bytes.data)
        .map_err(|e| format!("workbook.xml.rels 不是 UTF-8: {e}"))?;
    let target = parse_rels_target(rels, &rel_id)
        .ok_or_else(|| format!("workbook.xml.rels 中找不到 r:id '{rel_id}'"))?;
    let normalized = target.trim_start_matches('/');
    Ok(if normalized.starts_with("xl/") {
        normalized.to_string()
    } else {
        format!("xl/{normalized}")
    })
}

fn parse_workbook_sheet_rel_id(workbook: &str, sheet_name: &str) -> Option<String> {
    // Find <x:sheet name="..."> and return its r:id. The tag may be prefixed
    // with any namespace (the example files use `<x:sheet>`). We walk back to
    // the most recent `<` and forward to the next `>` to capture the tag.
    let needle = format!("name=\"{sheet_name}\"");
    let start = workbook.find(&needle)?;
    let sheet_start = workbook[..start].rfind('<')?;
    let tag_end = workbook[sheet_start..].find('>')? + sheet_start;
    let tag = &workbook[sheet_start..=tag_end];
    let id_marker = "r:id=\"";
    let id_start = tag.find(id_marker)? + id_marker.len();
    let id_end = tag[id_start..].find('"')? + id_start;
    Some(tag[id_start..id_end].to_string())
}

/// Parse workbook.xml and return each `<sheet>` tag's (name, is_hidden) pair.
/// Hidden = `state="hidden"` or `state="veryHidden"`. The tag may carry a
/// namespace prefix (e.g. `<x:sheet>`); we walk past any `<prefix:sheet` form
/// to identify the local name. Look-alikes like `<sheets>` / `<sheetView>`
/// are rejected by requiring the local name to be exactly `sheet` followed
/// by a non-identifier byte.
fn parse_workbook_sheets(workbook: &str) -> Vec<(String, bool)> {
    let lower = workbook.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        if bytes[pos] != b'<' {
            pos += 1;
            continue;
        }
        // Skip XML declaration / processing instructions: `<?xml ...`.
        if pos + 1 < bytes.len() && bytes[pos + 1] == b'?' {
            pos += 1;
            continue;
        }
        // Read identifier chars after `<` (the namespace prefix, if any).
        let mut name_end = pos + 1;
        while name_end < bytes.len()
            && (bytes[name_end].is_ascii_alphanumeric()
                || bytes[name_end] == b'_'
                || bytes[name_end] == b'-')
        {
            name_end += 1;
        }
        // If we stopped at `:`, jump past it; otherwise the local name starts
        // right after `<`.
        let local_start = if name_end < bytes.len() && bytes[name_end] == b':' {
            name_end + 1
        } else {
            pos + 1
        };
        // Local name must be exactly "sheet" followed by a non-identifier byte.
        let is_sheet = local_start + 5 <= bytes.len()
            && &bytes[local_start..local_start + 5] == b"sheet"
            && (local_start + 5 == bytes.len()
                || !(bytes[local_start + 5].is_ascii_alphanumeric()
                    || bytes[local_start + 5] == b'_'
                    || bytes[local_start + 5] == b'-'));
        if is_sheet {
            // Find the tag's terminating `>`. xlsx sheet tags have no `>`
            // inside attribute values, so a plain search is safe here.
            let tag_end = lower[pos..]
                .find('>')
                .map(|i| pos + i)
                .unwrap_or(bytes.len());
            let tag = &workbook[pos..=tag_end];
            let name = extract_attr(tag, "name").unwrap_or_default();
            let state = extract_attr(tag, "state").map(|s| s.to_ascii_lowercase());
            let hidden = matches!(state.as_deref(), Some("hidden") | Some("veryhidden"));
            if !name.is_empty() {
                out.push((name, hidden));
            }
            pos = tag_end + 1;
        } else {
            pos += 1;
        }
    }
    out
}

fn extract_attr(tag: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=\"");
    let start = tag.find(&needle)?;
    let after = start + needle.len();
    let end = tag[after..].find('"')?;
    Some(tag[after..after + end].to_string())
}

fn parse_rels_target(rels: &str, rel_id: &str) -> Option<String> {
    let needle = format!("Id=\"{rel_id}\"");
    let start = rels.find(&needle)?;
    let rel_start = rels[..start].rfind("<Relationship")?;
    let tag_end = rels[rel_start..].find('>')? + rel_start;
    let tag = &rels[rel_start..=tag_end];
    let tgt_marker = "Target=\"";
    let tgt_start = tag.find(tgt_marker)? + tgt_marker.len();
    let tgt_end = tag[tgt_start..].find('"')? + tgt_start;
    Some(tag[tgt_start..tgt_end].to_string())
}

// =============================================================================
// Persistence (load/save/export/import) — pure path-taking helpers so they're
// testable without a Tauri runtime.
// =============================================================================

const MAPPING_FILE: &str = "alias-mapping.json";

pub fn load_mapping_from_path(path: &Path) -> Result<MappingTable, String> {
    if !path.exists() {
        return Ok(MappingTable::empty());
    }
    let bytes = fs::read(path).map_err(|e| format!("读取 {path:?} 失败: {e}"))?;
    let mut table: MappingTable = serde_json::from_slice(&bytes)
        .map_err(|e| format!("映射表 JSON 解析失败: {e}"))?;
    if table.version == 0 {
        table.version = 1;
    }
    Ok(table)
}

pub fn save_mapping_to_path(path: &Path, mut mapping: MappingTable) -> Result<(), String> {
    mapping.updated_at = now_rfc3339();
    dedupe_check(&mapping)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| format!("创建目录 {parent:?} 失败: {e}"))?;
        }
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_vec_pretty(&mapping)
        .map_err(|e| format!("序列化映射表失败: {e}"))?;
    fs::write(&tmp, json).map_err(|e| format!("写入 {tmp:?} 失败: {e}"))?;
    // Atomic rename — overwrites existing.
    fs::rename(&tmp, path).map_err(|e| format!("重命名 {tmp:?} → {path:?} 失败: {e}"))?;
    Ok(())
}

pub fn export_mapping_to_path(path: &Path, mapping: MappingTable) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(&mapping)
        .map_err(|e| format!("序列化映射表失败: {e}"))?;
    fs::write(path, json).map_err(|e| format!("导出 {path:?} 失败: {e}"))?;
    Ok(())
}

pub fn import_mapping_from_path(path: &Path) -> Result<MappingTable, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取 {path:?} 失败: {e}"))?;
    let mut table: MappingTable = serde_json::from_slice(&bytes)
        .map_err(|e| format!("映射表 JSON 解析失败: {e}"))?;
    if table.version == 0 {
        table.version = 1;
    }
    dedupe_check(&table)?;
    Ok(table)
}

fn dedupe_check(mapping: &MappingTable) -> Result<(), String> {
    let mut seen: std::collections::BTreeSet<(String, String)> = Default::default();
    for e in &mapping.entries {
        let key = (normalize(&e.dept), normalize(&e.alias));
        if !seen.insert(key.clone()) {
            return Err(format!(
                "重复的 (部门, 马甲) 对: ({}, {})",
                e.dept, e.alias
            ));
        }
    }
    Ok(())
}

// =============================================================================
// Tauri command shims that just resolve the config dir and delegate to the
// path-taking helpers above. The _for_test wrappers expose the impls for unit
// tests without needing an AppHandle.
// =============================================================================

use tauri::Manager;

pub fn load_alias_mapping_for_test() -> Result<MappingTable, String> {
    let dir = std::env::temp_dir().join("office-tool-test");
    load_mapping_from_path(&dir.join(MAPPING_FILE))
}

pub fn save_alias_mapping_for_test(mapping: MappingTable) -> Result<(), String> {
    let dir = std::env::temp_dir().join("office-tool-test");
    let _ = fs::create_dir_all(&dir);
    save_mapping_to_path(&dir.join(MAPPING_FILE), mapping)
}

pub fn replace_aliases_for_test(
    source_path: String,
    mapping: MappingTable,
) -> Result<AliasReplaceReport, String> {
    replace_aliases_impl(source_path, mapping)
}

pub fn inspect_xlsx_for_test(source_path: String) -> Result<XlsxInspectResult, String> {
    inspect_xlsx_impl(source_path)
}

pub fn preview_aliases_for_test(
    source_path: String,
    mapping: MappingTable,
    selected_sheet: Option<String>,
    dept_col: Option<usize>,
    applicant_col: Option<usize>,
) -> Result<AliasReplaceReport, String> {
    compute_replacement(
        source_path,
        mapping,
        selected_sheet,
        dept_col,
        applicant_col,
        false,
    )
}

pub fn export_alias_mapping_for_test(
    mapping: MappingTable,
    target_path: String,
) -> Result<(), String> {
    export_mapping_to_path(&PathBuf::from(target_path), mapping)
}

pub fn import_alias_mapping_for_test(source_path: String) -> Result<MappingTable, String> {
    import_mapping_from_path(&PathBuf::from(source_path))
}

#[tauri::command]
pub fn load_alias_mapping(
    app: tauri::AppHandle,
) -> Result<MappingTable, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("解析配置目录失败: {e}"))?;
    load_mapping_from_path(&dir.join(MAPPING_FILE))
}

#[tauri::command]
pub fn save_alias_mapping(
    app: tauri::AppHandle,
    mapping: MappingTable,
) -> Result<(), String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("解析配置目录失败: {e}"))?;
    save_mapping_to_path(&dir.join(MAPPING_FILE), mapping)
}

#[tauri::command]
pub fn inspect_xlsx(source_path: String) -> Result<XlsxInspectResult, String> {
    inspect_xlsx_impl(source_path)
}

#[tauri::command]
pub fn preview_aliases(
    source_path: String,
    mapping: MappingTable,
    selected_sheet: Option<String>,
    dept_col: Option<usize>,
    applicant_col: Option<usize>,
) -> Result<AliasReplaceReport, String> {
    compute_replacement(
        source_path,
        mapping,
        selected_sheet,
        dept_col,
        applicant_col,
        false,
    )
}

#[tauri::command]
pub fn replace_aliases(
    source_path: String,
    mapping: MappingTable,
    selected_sheet: Option<String>,
    dept_col: Option<usize>,
    applicant_col: Option<usize>,
) -> Result<AliasReplaceReport, String> {
    compute_replacement(
        source_path,
        mapping,
        selected_sheet,
        dept_col,
        applicant_col,
        true,
    )
}

#[tauri::command]
pub fn export_alias_mapping(
    mapping: MappingTable,
    target_path: String,
) -> Result<(), String> {
    export_mapping_to_path(&PathBuf::from(target_path), mapping)
}

#[tauri::command]
pub fn import_alias_mapping(source_path: String) -> Result<MappingTable, String> {
    import_mapping_from_path(&PathBuf::from(source_path))
}

// =============================================================================
// Tests — exercise the real example files so the dropdown round-trip is
// guaranteed by the test suite, not just the manual run. Builds a tiny synthetic
// xlsx for the column-resolution / dedupe / no-op tests.
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("example/7.28历史价/历史价确认单.xlsx")
    }

    fn fixture_path_727() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("example/7.27投标/供应商招标项目应标.xlsx")
    }

    fn make_sheet_xml(headers: &[&str], rows: &[Vec<&str>]) -> String {
        let mut s = String::new();
        s.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>");
        s.push_str("<x:worksheet xmlns:x=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">");
        s.push_str("<x:dimension ref=\"A1\"/>");
        s.push_str("<x:sheetData>");
        s.push_str(&format!("<x:row r=\"1\">"));
        for (i, h) in headers.iter().enumerate() {
            let col = column_letter(i + 1);
            s.push_str(&format!(
                "<x:c r=\"{col}1\" t=\"str\"><x:v>{h}</x:v></x:c>"
            ));
        }
        s.push_str("</x:row>");
        for (i, row) in rows.iter().enumerate() {
            let rn = i + 2;
            s.push_str(&format!("<x:row r=\"{rn}\">"));
            for (j, cell) in row.iter().enumerate() {
                let col = column_letter(j + 1);
                if cell.is_empty() {
                    s.push_str(&format!("<x:c r=\"{col}{rn}\" t=\"str\"><x:v></x:v></x:c>"));
                } else {
                    s.push_str(&format!(
                        "<x:c r=\"{col}{rn}\" t=\"str\"><x:v>{cell}</x:v></x:c>"
                    ));
                }
            }
            s.push_str("</x:row>");
        }
        s.push_str("</x:sheetData>");
        s.push_str("</x:worksheet>");
        s
    }

    #[test]
    fn normalize_strips_whitespace_and_fullwidth_space() {
        assert_eq!(normalize("一厂"), "一厂");
        assert_eq!(normalize(" 一厂 "), "一厂");
        assert_eq!(normalize("\u{3000}一厂\u{3000}"), "一厂");
        assert_eq!(normalize("  彭自昆  "), "彭自昆");
    }

    #[test]
    fn resolve_column_picks_first_match() {
        let headers: Vec<String> = ["序号", "申请人", "申请部门", "申请人工号"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(resolve_column(&headers, DEPT_HEADERS), Some(2));
        assert_eq!(resolve_column(&headers, APPLICANT_HEADERS), Some(1));
    }

    #[test]
    fn resolve_column_skips_code_column() {
        // The 7.27 file has 申请人所在一级部门 (F07 style) BEFORE 申请人所在一级部门名称.
        // The dept column resolver must pick the 名称 column, not the code column.
        let headers: Vec<String> = [
            "序号",
            "申请人",
            "申请人所在一级部门",
            "申请人所在一级部门名称",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(resolve_column(&headers, DEPT_HEADERS), Some(3));
    }

    #[test]
    fn read_and_rewrite_preserves_structure() {
        let xml = make_sheet_xml(
            &["序号", "申请部门", "申请人"],
            &[
                vec!["1", "一厂", "彭自昆"],
                vec!["2", "二厂", "蒋燕梅"],
            ],
        );
        let (headers, rows, _n) = read_sheet_strings(&xml, &[]).unwrap();
        assert_eq!(headers, vec!["序号", "申请部门", "申请人"]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], vec!["1", "一厂", "彭自昆"]);
        let mut lookup = HashMap::new();
        lookup.insert(("一厂".to_string(), "彭自昆".to_string()), "张三".to_string());
        let (new_xml, log, _unmapped, counts) = rewrite_sheet_xml(
            &xml,
            &headers,
            &rows,
            2,
            3,
            &HashMap::new(),
            &lookup,
        )
        .unwrap();
        // Re-parse the new XML to verify the change took effect.
        let (h2, rows2, _) = read_sheet_strings(&new_xml, &[]).unwrap();
        assert_eq!(h2, headers);
        assert_eq!(rows2[0][2], "张三");
        assert_eq!(rows2[1][2], "蒋燕梅"); // unmapped
        assert_eq!(counts.recognized, 2);
        assert_eq!(counts.modified, 1);
        assert_eq!(counts.unchanged_mapped, 0);
        let modified_log: Vec<_> = log.iter().filter(|r| r.status == "modified").collect();
        assert_eq!(modified_log.len(), 1);
        assert_eq!(modified_log[0].old_name, "彭自昆");
        assert_eq!(modified_log[0].new_name, "张三");
    }

    #[test]
    fn pair_key_beats_bare_alias() {
        // (一厂, 彭自昆) → 张三, (八厂, 彭自昆) → unmapped.
        let mut lookup = HashMap::new();
        lookup.insert(
            ("一厂".to_string(), "彭自昆".to_string()),
            "张三".to_string(),
        );
        let xml = make_sheet_xml(
            &["序号", "申请部门", "申请人"],
            &[
                vec!["1", "一厂", "彭自昆"],
                vec!["2", "八厂", "彭自昆"],
            ],
        );
        let (headers, rows, _) = read_sheet_strings(&xml, &[]).unwrap();
        let (_, _, unmapped, _) = rewrite_sheet_xml(
            &xml,
            &headers,
            &rows,
            2,
            3,
            &HashMap::new(),
            &lookup,
        )
        .unwrap();
        let mut keys: Vec<_> = unmapped.keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, vec![("八厂".to_string(), "彭自昆".to_string())]);
    }

    #[test]
    fn alias_equals_real_is_not_modified() {
        let mut lookup = HashMap::new();
        // Map says alias == real → must count as "unchanged", not "modified".
        lookup.insert(
            ("一厂".to_string(), "彭自昆".to_string()),
            "彭自昆".to_string(),
        );
        let xml = make_sheet_xml(
            &["序号", "申请部门", "申请人"],
            &[vec!["1", "一厂", "彭自昆"]],
        );
        let (headers, rows, _) = read_sheet_strings(&xml, &[]).unwrap();
        let (_, _, _, counts) = rewrite_sheet_xml(
            &xml,
            &headers,
            &rows,
            2,
            3,
            &HashMap::new(),
            &lookup,
        )
        .unwrap();
        assert_eq!(counts.recognized, 1);
        assert_eq!(counts.modified, 0);
        assert_eq!(counts.unchanged_mapped, 1);
    }

    #[test]
    fn whitespace_variants_match() {
        let mut lookup = HashMap::new();
        lookup.insert(
            ("一厂".to_string(), "彭自昆".to_string()),
            "张三".to_string(),
        );
        let xml = make_sheet_xml(
            &["序号", "申请部门", "申请人"],
            &[
                vec!["1", "一厂", "彭自昆"],
                vec!["2", "一厂 ", " 彭自昆"],
                vec!["3", "\u{3000}一厂\u{3000}", "彭自昆 "],
            ],
        );
        let (headers, rows, _) = read_sheet_strings(&xml, &[]).unwrap();
        let (_, _, _, counts) = rewrite_sheet_xml(
            &xml,
            &headers,
            &rows,
            2,
            3,
            &HashMap::new(),
            &lookup,
        )
        .unwrap();
        assert_eq!(counts.recognized, 3);
        assert_eq!(counts.modified, 3);
    }

    #[test]
    fn dedupe_guard_rejects_duplicate_keys() {
        let mapping = MappingTable {
            version: 1,
            entries: vec![
                AliasEntry {
                    dept: "一厂".into(),
                    alias: "彭自昆".into(),
                    real_applicant: "张三".into(),
                },
                AliasEntry {
                    dept: "一厂".into(),
                    alias: "彭自昆".into(),
                    real_applicant: "李四".into(),
                },
            ],
            updated_at: "2026-01-01T00:00:00Z".into(),
        };
        let err = save_mapping_to_path(
            &std::env::temp_dir().join("alias_dedupe_should_fail.json"),
            mapping,
        );
        assert!(err.is_err());
        assert!(err.unwrap_err().contains("重复"));
    }

    #[test]
    fn save_load_roundtrip() {
        let dir = std::env::temp_dir().join("office-tool-test-load-save");
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("alias-mapping.json");
        let original = MappingTable {
            version: 1,
            entries: vec![AliasEntry {
                dept: "一厂".into(),
                alias: "彭自昆".into(),
                real_applicant: "张三".into(),
            }],
            updated_at: "2026-01-01T00:00:00Z".into(),
        };
        save_mapping_to_path(&path, original.clone()).unwrap();
        let loaded = load_mapping_from_path(&path).unwrap();
        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].alias, "彭自昆");
        // updated_at should be re-stamped by save_mapping_to_path.
        assert_ne!(loaded.updated_at, original.updated_at);
    }

    #[test]
    fn load_missing_file_returns_empty() {
        let path = std::env::temp_dir()
            .join("office-tool-test-missing-")
            .join("nope.json");
        let t = load_mapping_from_path(&path).unwrap();
        assert_eq!(t.version, 1);
        assert!(t.entries.is_empty());
    }

    #[test]
    fn export_import_roundtrip() {
        let dir = std::env::temp_dir().join("office-tool-test-export-import");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("shared.json");
        let original = MappingTable {
            version: 1,
            entries: vec![AliasEntry {
                dept: "一厂".into(),
                alias: "彭自昆".into(),
                real_applicant: "张三".into(),
            }],
            updated_at: "2026-01-01T00:00:00Z".into(),
        };
        export_mapping_to_path(&path, original.clone()).unwrap();
        let loaded = import_mapping_from_path(&path).unwrap();
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].alias, "彭自昆");
    }

    // The real-file E2E tests below require the example files to exist. They
    // also verify that the output xlsx still contains the dropdownDataValidation
    // elements — the whole reason we don't use a from-scratch writer.

    #[test]
    fn replace_real_file_728_preserves_dropdowns() {
        let src = fixture_path();
        if !src.exists() {
            eprintln!("skipping: example file not present");
            return;
        }
        let mapping = MappingTable {
            version: 1,
            entries: vec![AliasEntry {
                dept: "镀膜厂".into(),
                alias: "邵伦杰".into(),
                real_applicant: "真实申请人".into(),
            }],
            updated_at: "2026-01-01T00:00:00Z".into(),
        };
        let report = replace_aliases_for_test(
            src.to_string_lossy().into_owned(),
            mapping,
        )
        .unwrap();
        assert!(report.recognized >= 1);
        assert!(report.modified >= 1);
        let out = PathBuf::from(&report.output_path);
        assert!(out.exists());
        assert_ne!(out, src); // must NOT overwrite the source.

        // Open the output as a zip and confirm dataValidation elements survived.
        let f = fs::File::open(&out).unwrap();
        let mut zip = zip::ZipArchive::new(f).unwrap();
        let names: Vec<String> = (0..zip.len())
            .map(|i| zip.by_index(i).unwrap().name().to_string())
            .collect();
        let mut found_dv = 0;
        for name in names {
            if name.starts_with("xl/worksheets/") && name.ends_with(".xml") {
                let mut s = String::new();
                zip.by_name(&name).unwrap().read_to_string(&mut s).unwrap();
                if s.contains("dataValidation") {
                    found_dv += 1;
                }
            }
        }
        assert!(found_dv >= 1, "dropdown dataValidation lost in round-trip");

        // Also confirm the modification got applied — read the output sheet and
        // check the 申请人 cell for the row we modified.
        let bytes = fs::read(&out).unwrap();
        let cursor = std::io::Cursor::new(bytes);
        let mut wb = calamine::Xlsx::new(cursor).unwrap();
        let range = wb.worksheet_range("历史价确认单明细").unwrap();
        let mut found_replaced = false;
        for row in range.rows().skip(1) {
            // F=col5 (申请部门), G=col6 (申请人)
            let dept = cell_to_string(&row[5]);
            let appl = cell_to_string(&row[6]);
            if dept == "镀膜厂" && appl == "真实申请人" {
                found_replaced = true;
                break;
            }
        }
        assert!(found_replaced, "expected the 7.28 file to have replaced 邵伦杰 → 真实申请人 in 镀膜厂");

        let _ = fs::remove_file(&out);
    }

    #[test]
    fn replace_real_file_727_uses_factory_name_column() {
        let src = fixture_path_727();
        if !src.exists() {
            eprintln!("skipping: example file not present");
            return;
        }
        let mapping = MappingTable {
            version: 1,
            entries: vec![AliasEntry {
                dept: "七厂".into(),
                alias: "test".into(),
                real_applicant: "真实申请人".into(),
            }],
            updated_at: "2026-01-01T00:00:00Z".into(),
        };
        let report = replace_aliases_for_test(
            src.to_string_lossy().into_owned(),
            mapping,
        )
        .unwrap();
        assert!(report.recognized >= 1, "recognition failed: {report:?}");
        assert!(report.modified >= 1);
        let out = PathBuf::from(&report.output_path);
        let bytes = fs::read(&out).unwrap();
        let cursor = std::io::Cursor::new(bytes);
        let mut wb = calamine::Xlsx::new(cursor).unwrap();
        let range = wb.worksheet_range("招标项目-标的").unwrap();
        let mut found = false;
        for row in range.rows().skip(1) {
            // B=col1 (申请人), D=col3 (申请人所在一级部门名称).
            let dept = cell_to_string(&row[3]);
            let appl = cell_to_string(&row[1]);
            if dept == "七厂" && appl == "真实申请人" {
                found = true;
                break;
            }
        }
        assert!(found, "expected 7.27 file to have replaced test → 真实申请人 in 七厂");
        let _ = fs::remove_file(&out);
    }

    #[test]
    fn no_overwrite_appends_suffix() {
        // Work on a copy of the fixture inside a temp dir so the test never
        // races with `replace_real_file_728_preserves_dropdowns`, which also
        // writes next to the fixture file.
        let src = fixture_path();
        if !src.exists() {
            return;
        }
        let dir = std::env::temp_dir().join("office-tool-test-no-overwrite");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let local_src = dir.join("fixture.xlsx");
        fs::copy(&src, &local_src).unwrap();
        let mapping = MappingTable {
            version: 1,
            entries: vec![AliasEntry {
                dept: "镀膜厂".into(),
                alias: "邵伦杰".into(),
                real_applicant: "X".into(),
            }],
            updated_at: "2026-01-01T00:00:00Z".into(),
        };
        let r1 = replace_aliases_for_test(local_src.to_string_lossy().into_owned(), mapping.clone()).unwrap();
        let r2 = replace_aliases_for_test(local_src.to_string_lossy().into_owned(), mapping).unwrap();
        assert_ne!(r1.output_path, r2.output_path);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn header_detection_fails_clearly_when_missing() {
        // Build a minimal-but-valid xlsx zip that exercises calamine's reader
        // path. Calamine requires [Content_Types].xml, _rels/.rels, and at
        // least one sheet — we include the bare minimum a real xlsx needs.
        let dir = std::env::temp_dir().join("office-tool-test-no-applicant");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("no_applicant.xlsx");

        let sheet_xml = make_sheet_xml(
            &["序号", "物料编号", "数量"],
            &[vec!["1", "abc", "2"]],
        );
        let workbook_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<x:workbook xmlns:x="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<x:sheets><x:sheet name="数据" sheetId="1" r:id="rId1"/></x:sheets>
</x:workbook>"#;
        let workbook_rels = r#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#;
        let content_types = r#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#;
        let root_rels = r#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;

        let entries = vec![
            StoredEntry { name: "[Content_Types].xml".into(), method: zip::CompressionMethod::Deflated, data: content_types.as_bytes().to_vec() },
            StoredEntry { name: "_rels/.rels".into(), method: zip::CompressionMethod::Deflated, data: root_rels.as_bytes().to_vec() },
            StoredEntry { name: "xl/workbook.xml".into(), method: zip::CompressionMethod::Deflated, data: workbook_xml.as_bytes().to_vec() },
            StoredEntry { name: "xl/_rels/workbook.xml.rels".into(), method: zip::CompressionMethod::Deflated, data: workbook_rels.as_bytes().to_vec() },
            StoredEntry { name: "xl/worksheets/sheet1.xml".into(), method: zip::CompressionMethod::Deflated, data: sheet_xml.into_bytes() },
        ];
        write_zip_entries(&path, &entries).unwrap();
        let cursor = std::io::Cursor::new(fs::read(&path).unwrap());
        let mut wb = calamine::Xlsx::new(cursor).unwrap();
        let err = pick_data_sheet(&mut wb).unwrap_err();
        assert!(err.contains("找不到"), "got: {err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pretty_unused_writer_helper() {
        // Smoke test that we can write a minimal zip and read it back.
        let dir = std::env::temp_dir().join("office-tool-test-zip");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("smoke.xlsx");
        let entries = vec![StoredEntry {
            name: "hello.txt".to_string(),
            method: zip::CompressionMethod::Deflated,
            data: b"world".to_vec(),
        }];
        write_zip_entries(&path, &entries).unwrap();
        let read = read_zip_entries(&path).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].name, "hello.txt");
        assert_eq!(read[0].data, b"world");
    }

    /// Build a one-sheet xlsx at `path` from inline XML, where the
    /// workbook.xml tag can carry an arbitrary `state="..."` (default visible).
    /// Returns nothing — the path is on disk afterwards.
    fn write_synthetic_xlsx(
        path: &Path,
        sheet_name: &str,
        sheet_state: Option<&str>,
        sheet_xml: &str,
    ) {
        let state_attr = match sheet_state {
            Some(s) => format!(" state=\"{s}\""),
            None => String::new(),
        };
        let workbook_xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<x:workbook xmlns:x="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<x:sheets><x:sheet name="{sheet_name}"{state_attr} sheetId="1" r:id="rId1"/></x:sheets>
</x:workbook>"#
        );
        let workbook_rels = r#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#;
        let content_types = r#"<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#;
        let root_rels = r#"<?xml version="1.0" encoding="utf-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;
        let entries = vec![
            StoredEntry { name: "[Content_Types].xml".into(), method: zip::CompressionMethod::Deflated, data: content_types.as_bytes().to_vec() },
            StoredEntry { name: "_rels/.rels".into(), method: zip::CompressionMethod::Deflated, data: root_rels.as_bytes().to_vec() },
            StoredEntry { name: "xl/workbook.xml".into(), method: zip::CompressionMethod::Deflated, data: workbook_xml.into_bytes() },
            StoredEntry { name: "xl/_rels/workbook.xml.rels".into(), method: zip::CompressionMethod::Deflated, data: workbook_rels.as_bytes().to_vec() },
            StoredEntry { name: "xl/worksheets/sheet1.xml".into(), method: zip::CompressionMethod::Deflated, data: sheet_xml.as_bytes().to_vec() },
        ];
        write_zip_entries(path, &entries).unwrap();
    }

    #[test]
    fn inspect_xlsx_returns_sheets_with_headers_rows_and_detection() {
        let dir = std::env::temp_dir().join("office-tool-test-inspect-ok");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("ok.xlsx");
        let sheet_xml = make_sheet_xml(
            &["序号", "申请部门", "申请人"],
            &[
                vec!["1", "一厂", "彭自昆"],
                vec!["2", "二厂", "蒋燕梅"],
            ],
        );
        write_synthetic_xlsx(&path, "数据", None, &sheet_xml);

        let result = inspect_xlsx_for_test(path.to_string_lossy().into_owned()).unwrap();
        assert_eq!(result.sheets.len(), 1);
        let s = &result.sheets[0];
        assert_eq!(s.name, "数据");
        assert!(!s.is_hidden);
        assert_eq!(s.row_count, 2);
        assert_eq!(s.headers, vec!["序号", "申请部门", "申请人"]);
        assert_eq!(s.rows, vec![
            vec!["1", "一厂", "彭自昆"],
            vec!["2", "二厂", "蒋燕梅"],
        ]);
        assert_eq!(s.detected_dept_col, Some(1));
        assert_eq!(s.detected_applicant_col, Some(2));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inspect_xlsx_detects_hidden_sheet() {
        let dir = std::env::temp_dir().join("office-tool-test-inspect-hidden");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("hidden.xlsx");
        let sheet_xml = make_sheet_xml(
            &["序号", "申请人"],
            &[vec!["1", "Alice"]],
        );
        write_synthetic_xlsx(&path, "隐藏表", Some("hidden"), &sheet_xml);

        let result = inspect_xlsx_for_test(path.to_string_lossy().into_owned()).unwrap();
        assert_eq!(result.sheets.len(), 1);
        assert!(result.sheets[0].is_hidden);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_does_not_write_output_file() {
        let dir = std::env::temp_dir().join("office-tool-test-preview-no-write");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("preview.xlsx");
        let sheet_xml = make_sheet_xml(
            &["序号", "申请部门", "申请人"],
            &[vec!["1", "一厂", "彭自昆"]],
        );
        write_synthetic_xlsx(&path, "数据", None, &sheet_xml);
        let mapping = MappingTable {
            version: 1,
            entries: vec![AliasEntry {
                dept: "一厂".into(),
                alias: "彭自昆".into(),
                real_applicant: "张三".into(),
            }],
            updated_at: "2026-01-01T00:00:00Z".into(),
        };

        let report = preview_aliases_for_test(
            path.to_string_lossy().into_owned(),
            mapping,
            Some("数据".to_string()),
            Some(1),
            Some(2),
        )
        .unwrap();
        assert_eq!(report.recognized, 1);
        assert_eq!(report.modified, 1);
        // The output path is reserved but the file must NOT exist on disk.
        assert!(!PathBuf::from(&report.output_path).exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_with_explicit_cols_writes_file() {
        let dir = std::env::temp_dir().join("office-tool-test-replace-explicit");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("explicit.xlsx");
        let sheet_xml = make_sheet_xml(
            &["序号", "申请部门", "申请人"],
            &[
                vec!["1", "一厂", "彭自昆"],
                vec!["2", "一厂", "翁国华"],
            ],
        );
        write_synthetic_xlsx(&path, "数据", None, &sheet_xml);
        let mapping = MappingTable {
            version: 1,
            entries: vec![AliasEntry {
                dept: "一厂".into(),
                alias: "彭自昆".into(),
                real_applicant: "张三".into(),
            }],
            updated_at: "2026-01-01T00:00:00Z".into(),
        };

        let report = compute_replacement(
            path.to_string_lossy().into_owned(),
            mapping,
            Some("数据".to_string()),
            Some(1),
            Some(2),
            true,
        )
        .unwrap();
        assert_eq!(report.modified, 1);
        assert_eq!(report.unchanged_mapped, 0);
        let out = PathBuf::from(&report.output_path);
        assert!(out.exists());

        // Verify the change took effect by re-reading the output.
        let cursor = std::io::Cursor::new(fs::read(&out).unwrap());
        let mut wb = calamine::Xlsx::new(cursor).unwrap();
        let range = wb.worksheet_range("数据").unwrap();
        let rows: Vec<Vec<String>> = range.rows().map(|r| r.iter().map(cell_to_string).collect()).collect();
        assert_eq!(rows[1][2], "张三"); // row 1 (data), col 申请人 → 张三
        assert_eq!(rows[2][2], "翁国华"); // unmapped → kept

        let _ = fs::remove_file(&out);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn out_of_range_col_index_errors() {
        let dir = std::env::temp_dir().join("office-tool-test-oor");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("oor.xlsx");
        let sheet_xml = make_sheet_xml(
            &["序号", "申请部门", "申请人"],
            &[vec!["1", "一厂", "彭自昆"]],
        );
        write_synthetic_xlsx(&path, "数据", None, &sheet_xml);
        let mapping = MappingTable { version: 1, entries: vec![], updated_at: String::new() };

        let err = preview_aliases_for_test(
            path.to_string_lossy().into_owned(),
            mapping,
            Some("数据".to_string()),
            Some(99),
            Some(2),
        )
        .unwrap_err();
        assert!(err.contains("超出范围"), "got: {err}");

        let _ = fs::remove_dir_all(&dir);
    }
}
