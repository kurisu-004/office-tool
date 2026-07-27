// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/

use calamine::{Data, Reader};
use serde::Serialize;

#[derive(Serialize)]
struct SheetData {
    name: String,
    headers: Vec<String>,   // first row, stringified
    rows: Vec<Vec<String>>, // remaining rows, every cell stringified
}

#[derive(Serialize)]
struct XlsxData {
    sheets: Vec<SheetData>,
}

/// Parse an xlsx byte stream into structured rows using calamine.
///
/// Frontend reads the selected file as `ArrayBuffer`, converts to `number[]`,
/// and sends it across IPC. Tauri serializes `Vec<u8>` natively, so we don't
/// need any extra capability — `core:default` covers it.
#[tauri::command]
fn read_xlsx(bytes: Vec<u8>) -> Result<XlsxData, String> {
    let cursor = std::io::Cursor::new(bytes);
    let mut wb = calamine::Xlsx::new(cursor).map_err(|e| format!("解析 xlsx 失败: {e}"))?;

    let mut sheets = Vec::new();
    for name in wb.sheet_names().to_owned() {
        let range = wb
            .worksheet_range(&name)
            .map_err(|e| format!("读取 sheet '{name}' 失败: {e}"))?;

        let mut rows_iter = range.rows();
        let headers: Vec<String> = match rows_iter.next() {
            Some(r) => r.iter().map(cell_to_string).collect(),
            None => Vec::new(),
        };
        let rows = rows_iter
            .map(|r| r.iter().map(cell_to_string).collect())
            .collect();

        sheets.push(SheetData {
            name: name.clone(),
            headers,
            rows,
        });
    }
    Ok(XlsxData { sheets })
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![read_xlsx])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}