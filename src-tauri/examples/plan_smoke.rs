use office_tool_lib::*;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: plan_smoke <DIR>");
    println!("==> 解析目录: {dir}");
    let plan = match plan_rename_for_test(dir.clone()) {
        Ok(p) => p,
        Err(e) => {
            println!("错误: {e}");
            return;
        }
    };
    println!("xlsx: {}", plan.xlsx_file);
    println!("zips: {:?}", plan.zips);
    println!("mappings: {}", plan.mappings.len());
    println!("warnings ({}):", plan.warnings.len());
    for w in &plan.warnings {
        println!("  - {w}");
    }
    println!("duplicate_groups: {}", plan.duplicate_groups);
    println!();
    println!("== 前 5 条映射 ==");
    for m in plan.mappings.iter().take(5) {
        println!(
            "  row={} zip={} col={} mat={} goods={} src={} → {}",
            m.row_index,
            m.source_zip,
            m.xlsx_column,
            m.material_number,
            m.goods_name,
            m.source_filename,
            m.target_filename
        );
    }
}