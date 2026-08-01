// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/

mod alias;

use calamine::{Data, Reader};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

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

// =============================================================================
// 图纸改名工具：扫描目录、解析 xlsx、解压 zip、按映射复制改名到 <源>/重命名/
// =============================================================================

/// 供集成测试调用的公开入口（与 plan_rename 同样逻辑）
pub fn plan_rename_for_test(source_dir: String) -> Result<DrawingPlan, String> {
    plan_rename_impl(source_dir)
}

/// 供集成测试调用的公开入口（与 execute_rename 同样逻辑）
pub fn execute_rename_for_test(plan: DrawingPlan) -> Result<RenameReport, String> {
    execute_rename_impl(plan)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameMapping {
    pub row_index: usize,
    pub source_zip: String,
    pub source_filename: String,
    pub extension: String,
    pub material_number: String,
    pub goods_name: String,
    pub target_basename: String,
    pub target_filename: String,
    pub xlsx_column: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawingPlan {
    pub xlsx_file: String,
    pub source_dir: String,
    pub zips: Vec<String>,
    pub mappings: Vec<RenameMapping>,
    pub warnings: Vec<String>,
    pub duplicate_groups: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameRecord {
    pub row_index: usize,
    pub source_zip: String,
    pub source_filename: String,
    pub target_filename: String,
    pub status: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameReport {
    pub output_dir: String,
    pub total: usize,
    pub renamed: usize,
    pub missing_source: usize,
    pub errors: usize,
    pub records: Vec<RenameRecord>,
    pub global_error: Option<String>,
}

/// 扫描目录、解析 xlsx，构建改名映射（不实际解压/复制）
#[tauri::command]
fn plan_rename(source_dir: String) -> Result<DrawingPlan, String> {
    plan_rename_impl(source_dir)
}

fn plan_rename_impl(source_dir: String) -> Result<DrawingPlan, String> {
    let source_path = PathBuf::from(&source_dir);
    if !source_path.is_dir() {
        return Err(format!("目录不存在: {}", source_path.display()));
    }

    let (xlsx_files, zip_files) = scan_dir_for_xlsx_zip(&source_path)?;

    if xlsx_files.is_empty() {
        return Err("目录中未找到 xlsx 文件".to_string());
    }
    if xlsx_files.len() > 1 {
        return Err(format!(
            "目录中应有且仅有 1 个 xlsx，实际找到 {} 个",
            xlsx_files.len()
        ));
    }

    let xlsx_path = source_path.join(&xlsx_files[0]);
    let mut warnings = Vec::new();

    let xlsx_bytes = std::fs::read(&xlsx_path).map_err(|e| format!("读取 xlsx 失败: {e}"))?;

    let mut mappings = parse_xlsx_mappings(&xlsx_bytes, &zip_files, &mut warnings)?;

    let dup_count = assign_target_basenames(&mut mappings);

    Ok(DrawingPlan {
        xlsx_file: xlsx_files[0].clone(),
        source_dir,
        zips: zip_files,
        mappings,
        warnings,
        duplicate_groups: dup_count,
    })
}

/// 按 plan 解压所有 zip，按映射复制改名到 <source_dir>/重命名/
#[tauri::command]
fn execute_rename(plan: DrawingPlan) -> Result<RenameReport, String> {
    execute_rename_impl(plan)
}

fn execute_rename_impl(plan: DrawingPlan) -> Result<RenameReport, String> {
    let source_dir = PathBuf::from(&plan.source_dir);
    let output_dir = source_dir.join("重命名");
    std::fs::create_dir_all(&output_dir).map_err(|e| format!("创建输出目录失败: {e}"))?;

    let temp_root = create_temp_dir()?;
    let mut all_records = Vec::new();
    let mut extraction_warnings = Vec::new();

    // 收集所有需要的 zip 去重
    let mut processed_zips = std::collections::HashSet::new();
    let zips_to_process: Vec<String> = plan
        .mappings
        .iter()
        .map(|m| m.source_zip.clone())
        .filter(|z| processed_zips.insert(z.clone()))
        .collect();

    for zip_name in &zips_to_process {
        let zip_path = source_dir.join(zip_name);
        let zip_temp = temp_root.join(zip_name);
        std::fs::create_dir_all(&zip_temp)
            .map_err(|e| format!("创建临时目录失败: {e}"))?;

        // 解压并收集原始名字节用于多编码回退
        let mut sidecar: HashMap<PathBuf, Vec<u8>> = HashMap::new();
        extract_zip_recursive(&zip_path, &zip_temp, 0, &mut extraction_warnings, &mut sidecar)?;

        // 处理该 zip 的 mappings
        let zip_mappings: Vec<&RenameMapping> =
            plan.mappings.iter().filter(|m| &m.source_zip == zip_name).collect();

        let is_attachment_zip = zip_name.contains("附件");

        // 跟踪已被 claim 的文件路径，避免多个 mapping 抢同一文件
        let mut used_paths: std::collections::HashSet<PathBuf> =
            std::collections::HashSet::new();

        for mapping in &zip_mappings {
            // 三级匹配：UTF-8 精确 → material 前缀 → 多编码精确
            let found_path = find_file_in_tree_matching(
                &zip_temp,
                &used_paths,
                &sidecar,
                |name, _bytes| name == mapping.source_filename,
            )
            .or_else(|| {
                if is_attachment_zip {
                    let prefix = format!("{} ", mapping.material_number);
                    find_file_in_tree_matching(
                        &zip_temp,
                        &used_paths,
                        &sidecar,
                        |name, _bytes| name.starts_with(&prefix),
                    )
                } else {
                    None
                }
            })
            .or_else(|| {
                // 多编码回退：把 zip 里的原始字节用 GBK/GB18030/Big5 解码再匹配
                let target = mapping.source_filename.clone();
                find_file_in_tree_matching(
                    &zip_temp,
                    &used_paths,
                    &sidecar,
                    |_name, bytes| match decode_filename(bytes) {
                        Some(decoded) => decoded == target,
                        None => false,
                    },
                )
            });

            if let Some(src) = found_path {
                used_paths.insert(src.clone());

                let target = unique_target_path(
                    &output_dir,
                    &mapping.target_basename,
                    &mapping.extension,
                );
                let final_name = target
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| mapping.target_filename.clone());

                match std::fs::copy(&src, &target) {
                    Ok(_) => {
                        let (status, message) = if final_name == mapping.target_filename {
                            ("renamed".to_string(), String::new())
                        } else {
                            (
                                "target_collision_resolved".to_string(),
                                format!("目标已存在，自动重命名为 {final_name}"),
                            )
                        };
                        all_records.push(RenameRecord {
                            row_index: mapping.row_index,
                            source_zip: zip_name.clone(),
                            source_filename: mapping.source_filename.clone(),
                            target_filename: final_name,
                            status,
                            message,
                        });
                    }
                    Err(e) => {
                        all_records.push(RenameRecord {
                            row_index: mapping.row_index,
                            source_zip: zip_name.clone(),
                            source_filename: mapping.source_filename.clone(),
                            target_filename: mapping.target_filename.clone(),
                            status: "error".to_string(),
                            message: format!("复制失败: {e}"),
                        });
                    }
                }
            } else {
                all_records.push(RenameRecord {
                    row_index: mapping.row_index,
                    source_zip: zip_name.clone(),
                    source_filename: mapping.source_filename.clone(),
                    target_filename: mapping.target_filename.clone(),
                    status: "missing_source".to_string(),
                    message: format!(
                        "在 {} 中未找到 {}",
                        zip_name, mapping.source_filename
                    ),
                });
            }
        }
    }

    // 清理临时目录
    let _ = std::fs::remove_dir_all(&temp_root);

    let total = all_records.len();
    let renamed = all_records.iter().filter(|r| r.status == "renamed").count();
    let missing_source = all_records
        .iter()
        .filter(|r| r.status == "missing_source")
        .count();
    let errors = all_records.iter().filter(|r| r.status == "error").count();

    let global_msgs = extraction_warnings;
    if global_msgs.is_empty() {
        Ok(RenameReport {
            output_dir: output_dir.to_string_lossy().into_owned(),
            total,
            renamed,
            missing_source,
            errors,
            records: all_records,
            global_error: None,
        })
    } else {
        Ok(RenameReport {
            output_dir: output_dir.to_string_lossy().into_owned(),
            total,
            renamed,
            missing_source,
            errors,
            records: all_records,
            global_error: Some(global_msgs.join("; ")),
        })
    }
}

// ---------- helpers ----------

fn scan_dir_for_xlsx_zip(dir: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    let mut xlsx_files = Vec::new();
    let mut zip_files = Vec::new();

    let entries = std::fs::read_dir(dir).map_err(|e| format!("读取目录失败: {e}"))?;

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        // 过滤掉 Office/WPS 锁文件、macOS .DS_Store、临时文件
        if name.starts_with(".~") || name.starts_with("~$") || name == ".DS_Store" {
            continue;
        }
        let ext_lower = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        match ext_lower.as_str() {
            "xlsx" | "xlsm" | "xlsb" => xlsx_files.push(name),
            "zip" => zip_files.push(name),
            _ => {}
        }
    }

    xlsx_files.sort();
    zip_files.sort();
    Ok((xlsx_files, zip_files))
}

fn parse_xlsx_mappings(
    bytes: &[u8],
    available_zips: &[String],
    warnings: &mut Vec<String>,
) -> Result<Vec<RenameMapping>, String> {
    let cursor = std::io::Cursor::new(bytes);
    let mut wb = calamine::Xlsx::new(cursor).map_err(|e| format!("解析 xlsx 失败: {e}"))?;

    let sheet_name = wb
        .sheet_names()
        .iter()
        .find(|n| {
            let s = n.as_str();
            s == "招标项目-标的" || s == "历史价确认单明细"
        })
        .cloned()
        .ok_or_else(|| "找不到工作表（招标项目-标的 / 历史价确认单明细）".to_string())?;

    let range = wb
        .worksheet_range(&sheet_name)
        .map_err(|e| format!("读取 sheet '{sheet_name}' 失败: {e}"))?;

    let mut rows_iter = range.rows();
    let headers: Vec<String> = match rows_iter.next() {
        Some(r) => r.iter().map(cell_to_string).collect(),
        None => return Err("sheet 为空".to_string()),
    };

    let col_design = headers.iter().position(|h| h == "方案/设计图纸");
    let col_attachment = headers.iter().position(|h| h == "附件");
    let col_mat = headers
        .iter()
        .position(|h| h == "物料编号")
        .ok_or_else(|| "缺少列: 物料编号".to_string())?;
    // 兼容两种货物名称列名：招标项目用 "货物(劳务)名称"；历史价单用 "物料名称"
    let col_name = headers
        .iter()
        .position(|h| h == "货物(劳务)名称" || h == "物料名称")
        .ok_or_else(|| "缺少列: 货物(劳务)名称 或 物料名称".to_string())?;

    if col_design.is_none() && col_attachment.is_none() {
        return Err("缺少列: 方案/设计图纸 或 附件".to_string());
    }

    // 按文件名特征匹配 zip
    let design_zip = available_zips
        .iter()
        .find(|z| z.contains("方案_设计图纸") || z.contains("设计图纸") || z.contains("图纸"))
        .cloned();
    let attachment_zip = available_zips
        .iter()
        .find(|z| z.contains("附件"))
        .cloned();

    let mut mappings = Vec::new();
    let mut row_index = 1usize;

    for row in rows_iter {
        row_index += 1;
        let get = |idx: usize| row.get(idx).map(cell_to_string).unwrap_or_default();
        let material = get(col_mat).trim().to_string();
        let goods_raw = get(col_name);
        let goods = sanitize_for_filename(&goods_raw);

        if material.is_empty() || goods.is_empty() || goods == "_" {
            warnings.push(format!(
                "第 {row_index} 行: 物料编号或货物名称为空，已跳过"
            ));
            continue;
        }

        // 处理 方案/设计图纸 列
        if let Some(col) = col_design {
            let cell = get(col);
            let mut filenames = extract_filenames_loose(&cell);

            // 兜底：列 F（紧邻的空列）
            if filenames.is_empty() {
                let f_cell = get(col + 1);
                if !f_cell.trim().is_empty() {
                    filenames.push(f_cell.trim().to_string());
                }
            }

            let zip_name = match design_zip.clone() {
                Some(z) => z,
                None => {
                    if !filenames.is_empty() {
                        warnings.push(format!(
                            "第 {row_index} 行: 有图纸但目录中找不到方案_设计图纸.zip"
                        ));
                    }
                    continue;
                }
            };

            if filenames.is_empty() {
                warnings.push(format!("第 {row_index} 行: 方案/设计图纸未找到 fileName"));
            } else {
                for filename in filenames {
                    let ext = split_extension(&filename);
                    mappings.push(RenameMapping {
                        row_index,
                        source_zip: zip_name.clone(),
                        source_filename: filename,
                        extension: ext,
                        material_number: material.clone(),
                        goods_name: goods.clone(),
                        target_basename: String::new(),
                        target_filename: String::new(),
                        xlsx_column: "方案/设计图纸".to_string(),
                    });
                }
            }
        }

        // 处理 附件 列
        if let Some(col) = col_attachment {
            let cell = get(col);
            let filenames = extract_filenames_loose(&cell);
            if filenames.is_empty() {
                continue;
            }
            let zip_name = match attachment_zip.clone() {
                Some(z) => z,
                None => {
                    warnings.push(format!(
                        "第 {row_index} 行: 有附件但目录中没有 附件.zip"
                    ));
                    continue;
                }
            };
            for filename in filenames {
                let ext = split_extension(&filename);
                mappings.push(RenameMapping {
                    row_index,
                    source_zip: zip_name.clone(),
                    source_filename: filename,
                    extension: ext,
                    material_number: material.clone(),
                    goods_name: goods.clone(),
                    target_basename: String::new(),
                    target_filename: String::new(),
                    xlsx_column: "附件".to_string(),
                });
            }
        }
    }

    Ok(mappings)
}

fn extract_filenames_loose(s: &str) -> Vec<String> {
    // 先尝试标准 JSON 解析
    if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(s) {
        let mut out = Vec::new();
        for v in arr {
            if let Some(fname) = v.get("fileName").and_then(|x| x.as_str()) {
                out.push(fname.to_string());
            }
        }
        return out;
    }
    // 回退：手写状态机
    let bytes = s.as_bytes();
    let needle = b"fileName";
    let mut out = Vec::new();
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let mut j = i + needle.len();
            while j < bytes.len() && (bytes[j] == b':' || bytes[j] == b' ' || bytes[j] == b'"') {
                j += 1;
            }
            let start = j;
            while j < bytes.len() && bytes[j] != b'"' {
                j += 1;
            }
            if j > start {
                out.push(String::from_utf8_lossy(&bytes[start..j]).into_owned());
            }
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

fn split_extension(filename: &str) -> String {
    if let Some(idx) = filename.rfind('.') {
        filename[idx + 1..].to_string()
    } else {
        String::new()
    }
}

fn sanitize_for_filename(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        return "_".to_string();
    }
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let cp = ch as u32;
        let bad = matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || cp < 0x20;
        out.push(if bad { '_' } else { ch });
    }
    let upper = out.to_uppercase();
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    let out = if reserved.contains(&upper.as_str()) {
        format!("_{out}")
    } else {
        out
    };
    let trimmed = out
        .trim_end_matches(['.', ' '])
        .to_string();
    if trimmed.is_empty() {
        "_".to_string()
    } else {
        trimmed
    }
}

fn assign_target_basenames(mappings: &mut [RenameMapping]) -> usize {
    let mut seen: HashMap<(String, String, String, String), Vec<usize>> = HashMap::new();
    let mut dup = 0usize;
    for (idx, m) in mappings.iter_mut().enumerate() {
        let key = (
            m.source_zip.clone(),
            m.material_number.clone(),
            m.goods_name.clone(),
            m.extension.clone(),
        );
        let counter = seen.entry(key).or_default();
        let n = counter.len();
        counter.push(idx);
        let basename = if n == 0 {
            format!("{}_{}", m.material_number, m.goods_name)
        } else {
            format!("{}_{}({})", m.material_number, m.goods_name, n)
        };
        m.target_basename = basename;
        m.target_filename = format!("{}.{}", m.target_basename, m.extension);
        if n > 0 {
            dup += 1;
        }
    }
    dup
}

fn create_temp_dir() -> Result<PathBuf, String> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| format!("获取时间失败: {e}"))?
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("office_tool_zip_{ts}"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建临时目录失败: {e}"))?;
    Ok(dir)
}

fn extract_zip_recursive(
    zip_path: &Path,
    out_dir: &Path,
    depth: usize,
    warnings: &mut Vec<String>,
    sidecar: &mut HashMap<PathBuf, Vec<u8>>,
) -> Result<(), String> {
    if depth > 3 {
        warnings.push(format!("嵌套 zip 过深，已跳过: {}", zip_path.display()));
        return Ok(());
    }

    let file = std::fs::File::open(zip_path)
        .map_err(|e| format!("打开 zip 失败 {}: {e}", zip_path.display()))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("读取 zip 失败: {e}"))?;

    for i in 0..archive.len() {
        let mut entry = match archive.by_index(i) {
            Ok(e) => e,
            Err(e) => {
                warnings.push(format!("读取 zip entry 失败: {e}"));
                continue;
            }
        };

        let entry_path = match entry.enclosed_name() {
            Some(p) => p.to_path_buf(),
            None => {
                warnings.push(format!("跳过非法路径: {}", entry.name()));
                continue;
            }
        };
        let outpath = out_dir.join(&entry_path);

        if entry.is_dir() {
            std::fs::create_dir_all(&outpath).ok();
            continue;
        }
        if let Some(parent) = outpath.parent() {
            std::fs::create_dir_all(parent).ok();
        }

        // 记录 entry 原始字节（用于多编码回退匹配）
        sidecar.insert(outpath.clone(), entry.name_raw().to_vec());

        let read_result = std::io::copy(
            &mut entry,
            &mut std::fs::File::create(&outpath)
                .unwrap_or_else(|_| std::fs::File::create("/dev/null").unwrap()),
        );
        if let Err(e) = read_result {
            warnings.push(format!("解压失败 {}: {e}", outpath.display()));
            continue;
        }

        // 若解压出来是嵌套 zip，递归解压到独立子目录；保留嵌套 zip 文件本身
        if outpath
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.eq_ignore_ascii_case("zip"))
            .unwrap_or(false)
        {
            let nested_dir = outpath.with_extension("zip_extracted");
            std::fs::create_dir_all(&nested_dir).ok();
            extract_zip_recursive(&outpath, &nested_dir, depth + 1, warnings, sidecar)?;
            // 不删除嵌套 zip 文件本身 —— xlsx 附件列可能引用它
        }
    }

    Ok(())
}

/// 在 root 目录下递归查找首个「未被 used 占用」且满足 matcher 的文件。
/// matcher 接收 (UTF-8 文件名, zip 原始名字节) 两个参数。
fn find_file_in_tree_matching<F>(
    root: &Path,
    used: &HashSet<PathBuf>,
    sidecar: &HashMap<PathBuf, Vec<u8>>,
    matcher: F,
) -> Option<PathBuf>
where
    F: Fn(&str, &[u8]) -> bool,
{
    fn walk<F>(
        dir: &Path,
        used: &HashSet<PathBuf>,
        sidecar: &HashMap<PathBuf, Vec<u8>>,
        matcher: &F,
        out: &mut Option<PathBuf>,
    ) where
        F: Fn(&str, &[u8]) -> bool,
    {
        if out.is_some() {
            return;
        }
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if used.contains(&path) {
                continue;
            }
            if path.is_dir() {
                walk(&path, used, sidecar, matcher, out);
                if out.is_some() {
                    return;
                }
            } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let bytes = sidecar.get(&path).cloned().unwrap_or_default();
                if matcher(name, &bytes) {
                    *out = Some(path);
                    return;
                }
            }
        }
    }
    let mut result = None;
    walk(root, used, sidecar, &matcher, &mut result);
    result
}

/// 把 zip entry 的原始字节依次尝试 UTF-8 / GBK / GB18030 / Big5 解码，
/// 返回任一编码解码出的字符串。
fn decode_filename(bytes: &[u8]) -> Option<String> {
    // 先尝试 UTF-8（绝大多数 zip 都用 UTF-8）
    if let Ok(s) = std::str::from_utf8(bytes) {
        return Some(s.to_string());
    }
    // 回退到常见中文编码
    for label in ["gbk", "gb18030", "big5"].iter() {
        if let Some(enc) = encoding_rs::Encoding::for_label_no_replacement(label.as_bytes()) {
            let (s, _, had_errors) = enc.decode(bytes);
            if !had_errors {
                return Some(s.into_owned());
            }
        }
    }
    None
}

fn unique_target_path(target_dir: &Path, base: &str, ext: &str) -> PathBuf {
    let mut candidate = target_dir.join(format!("{base}.{ext}"));
    let mut n = 1usize;
    while candidate.exists() {
        candidate = target_dir.join(format!("{base}({n}).{ext}"));
        n += 1;
    }
    candidate
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            read_xlsx,
            plan_rename,
            execute_rename,
            alias::load_alias_mapping,
            alias::save_alias_mapping,
            alias::inspect_xlsx,
            alias::preview_aliases,
            alias::replace_aliases,
            alias::export_alias_mapping,
            alias::import_alias_mapping
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}