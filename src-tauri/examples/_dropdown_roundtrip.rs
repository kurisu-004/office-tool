// One-shot verification that umya-spreadsheet preserves dropdown data-validation
// when mutating cells and writing to a new path. Read by the implementer once,
// then the file is deleted.

use std::io::Read;
use std::path::PathBuf;

fn main() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf();

    for (label, src_rel) in [
        ("A_7.28", "example/7.28历史价/历史价确认单.xlsx"),
        ("B_7.27", "example/7.27投标/供应商招标项目应标.xlsx"),
    ] {
        let src = workspace.join(src_rel);
        let dst = std::env::temp_dir().join(format!("alias_roundtrip_{label}.xlsx"));
        println!("=== {label} src={} ===", src.display());

        let mut book = umya_spreadsheet::reader::xlsx::read(&src).expect("open");
        println!("sheet_count: {}", book.sheet_count());

        // Show workbook xml to see if sheets list is parsed correctly.
        let names: Vec<String> = (0..book.sheet_count())
            .map(|i| book.sheet(i).map(|s| s.name().to_string()).unwrap_or_else(|e| format!("ERR:{e}")))
            .collect();
        println!("sheets by index: {names:?}");

        umya_spreadsheet::writer::xlsx::write(&book, &dst).expect("write");

        // Compare raw zip contents.
        for (tag, path) in [("src", &src), ("dst", &dst)] {
            let f = std::fs::File::open(path).unwrap_or_else(|e| panic!("open {tag}: {e}"));
            let mut zip = zip::ZipArchive::new(f).expect("zip");
            let names: Vec<String> = (0..zip.len())
                .map(|i| zip.by_index(i).unwrap().name().to_string())
                .collect();
            println!("  {tag} entries: {names:?}");
            for name in names {
                if name.starts_with("xl/worksheets/") && name.ends_with(".xml") {
                    let mut content = String::new();
                    zip.by_name(&name).unwrap().read_to_string(&mut content).unwrap();
                    let has_dv = content.contains("dataValidation");
                    let count = content.matches("<dataValidation").count();
                    println!("    {name}: hasDataValidation={has_dv} count={count}");
                }
            }
        }

        std::fs::remove_file(&dst).ok();
        println!();
    }
}
