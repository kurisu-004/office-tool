use office_tool_lib::*;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: execute_smoke <DIR>");
    println!("==> 端到端测试: {dir}");

    // 先做 plan
    let plan = match plan_rename_for_test(dir.clone()) {
        Ok(p) => p,
        Err(e) => {
            println!("plan 错误: {e}");
            return;
        }
    };
    println!("plan OK: {} mappings, {} zips", plan.mappings.len(), plan.zips.len());

    // 再做 execute
    let report = match execute_rename_for_test(plan) {
        Ok(r) => r,
        Err(e) => {
            println!("execute 错误: {e}");
            return;
        }
    };
    println!("\n== 执行结果 ==");
    println!("输出目录: {}", report.output_dir);
    println!("总计: {}", report.total);
    println!("成功: {}", report.renamed);
    println!("缺失: {}", report.missing_source);
    println!("失败: {}", report.errors);
    if let Some(g) = &report.global_error {
        println!("全局提示: {g}");
    }

    println!("\n== 记录详情 ==");
    for r in &report.records {
        println!(
            "  row={} zip={} src={} → {} [{}] {}",
            r.row_index,
            r.source_zip,
            r.source_filename,
            r.target_filename,
            r.status,
            r.message
        );
    }

    // 列出输出目录
    let out_path = std::path::PathBuf::from(&report.output_dir);
    println!("\n== 输出目录文件列表 ==");
    if let Ok(entries) = std::fs::read_dir(&out_path) {
        let mut files: Vec<_> = entries
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        for f in files {
            println!("  {f}");
        }
    }
}