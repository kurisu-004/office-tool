// 集成测试：直接调用 plan_rename_for_test 验证映射解析
// 跑法：cd src-tauri && cargo test --test plan_rename_smoke -- --nocapture

use office_tool_lib::*;

#[test]
fn plan_rename_on_7_28_history_dir() {
    let dir = std::path::PathBuf::from(
        "/Users/ren/Documents/Code/Tauri/office-tool/example/7.28历史价",
    );
    if !dir.exists() {
        eprintln!("跳过：测试目录不存在 {}", dir.display());
        return;
    }
    let plan = plan_rename_for_test(dir.to_string_lossy().into_owned())
        .expect("plan_rename 应成功");
    eprintln!("== 7.28历史价 plan ==");
    eprintln!("xlsx: {}", plan.xlsx_file);
    eprintln!("zips: {:?}", plan.zips);
    eprintln!("mappings: {}", plan.mappings.len());
    eprintln!("warnings: {:?}", plan.warnings);
    eprintln!("duplicate_groups: {}", plan.duplicate_groups);
    eprintln!("== 前 3 条映射 ==");
    for m in plan.mappings.iter().take(3) {
        eprintln!(
            "  row={} zip={} src={} mat={} goods={} target={} col={}",
            m.row_index,
            m.source_zip,
            m.source_filename,
            m.material_number,
            m.goods_name,
            m.target_filename,
            m.xlsx_column
        );
    }
    assert!(!plan.xlsx_file.is_empty(), "应找到 xlsx");
    assert!(!plan.zips.is_empty(), "应找到 zip");
    assert!(!plan.mappings.is_empty(), "应至少有 1 条映射");
    for m in &plan.mappings {
        assert!(!m.material_number.is_empty(), "物料编号不应为空");
        assert!(!m.goods_name.is_empty(), "货物名称不应为空");
        assert!(
            !m.target_filename.is_empty(),
            "target_filename 应被 pre-compute 填充"
        );
        assert!(
            m.target_filename.ends_with(&format!(".{}", m.extension)),
            "target 应包含扩展名"
        );
    }
}

#[test]
fn plan_rename_on_7_27_bid_dir() {
    let dir = std::path::PathBuf::from(
        "/Users/ren/Documents/Code/Tauri/office-tool/example/7.27投标",
    );
    if !dir.exists() {
        eprintln!("跳过：测试目录不存在 {}", dir.display());
        return;
    }
    let plan = plan_rename_for_test(dir.to_string_lossy().into_owned())
        .expect("plan_rename 应成功");
    eprintln!("== 7.27投标 plan ==");
    eprintln!("xlsx: {}", plan.xlsx_file);
    eprintln!("zips: {:?}", plan.zips);
    eprintln!("mappings: {}", plan.mappings.len());
    eprintln!("warnings 数量: {}", plan.warnings.len());
    assert_eq!(plan.zips.len(), 2, "7.27 应有 2 个 zip");
    let design_count = plan
        .mappings
        .iter()
        .filter(|m| m.xlsx_column == "方案/设计图纸")
        .count();
    let attach_count = plan
        .mappings
        .iter()
        .filter(|m| m.xlsx_column == "附件")
        .count();
    eprintln!("design mappings: {design_count}, attachment mappings: {attach_count}");
    assert!(design_count > 0, "应至少有 1 条 方案/设计图纸 映射");
}