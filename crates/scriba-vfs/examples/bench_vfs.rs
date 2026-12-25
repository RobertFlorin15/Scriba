use std::collections::VecDeque;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::Instant;

use scriba_core::{FilterSpec, ScribaUri, SortSpec, VfsProvider, compute_visible_indices};
use scriba_vfs::{GvfsProvider, LocalFsProvider};
use tempfile::TempDir;

const WARMUP_RUNS: usize = 1;
const TIMED_RUNS: usize = 5;
const EXTENSIONS: &[&str] = &["rs", "md", "txt", "png", "zip"];

fn median_ms(samples: &mut [f64]) -> f64 {
    samples.sort_by(|a, b| a.total_cmp(b));
    let mid = samples.len() / 2;
    if samples.len().is_multiple_of(2) {
        (samples[mid - 1] + samples[mid]) * 0.5
    } else {
        samples[mid]
    }
}

fn populate_flat_dir(root: &Path, count: usize) {
    let subdirs = (count / 1000).clamp(4, 20);
    for d in 0..subdirs {
        fs::create_dir_all(root.join(format!("folder_{d:02}"))).unwrap();
    }
    let file_count = count.saturating_sub(subdirs);
    for i in 0..file_count {
        let ext = EXTENSIONS[i % EXTENSIONS.len()];
        let p = root.join(format!("entry_{i:05}.{ext}"));
        File::create(&p).unwrap();
    }
}

fn populate_nested_tree(root: &Path) -> (usize, usize) {
    let mut main_files = 0usize;
    for d in 0..200 {
        let dir = root.join(format!("module_{d:03}"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..50 {
            let ext = EXTENSIONS[(d + f) % EXTENSIONS.len()];
            let name = if d % 20 == 0 && f == 0 {
                format!("needle_target_{d:03}.{ext}")
            } else {
                format!("item_{f:02}.{ext}")
            };
            File::create(dir.join(name)).unwrap();
            main_files += 1;
        }
    }

    let mut noise_files = 0usize;
    let nm = root.join("node_modules");
    for d in 0..40 {
        let dir = nm.join(format!("pkg_{d:02}"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..25 {
            File::create(dir.join(format!("needle_noise_{f:02}.js"))).unwrap();
            noise_files += 1;
        }
    }
    let git = root.join(".git/objects");
    for d in 0..40 {
        let dir = git.join(format!("{d:02}"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..25 {
            File::create(dir.join(format!("obj_{f:02}"))).unwrap();
            noise_files += 1;
        }
    }
    (main_files, noise_files)
}

async fn bench_read_dir(
    provider: &dyn VfsProvider,
    uri: &ScribaUri,
    sort: &SortSpec,
    filter: &FilterSpec,
) -> (usize, f64, f64, f64) {
    let t0 = Instant::now();
    let rx = provider.read_dir(uri);
    let mut entries = Vec::new();
    let mut first_batch_ms = None;
    while let Ok(batch_res) = rx.recv().await {
        let batch = batch_res.unwrap();
        if first_batch_ms.is_none() {
            first_batch_ms = Some(t0.elapsed().as_secs_f64() * 1000.0);
        }
        entries.extend(batch);
    }
    let full_enum_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let _visible = compute_visible_indices(&entries, sort, filter);
    let full_plus_sort_ms = t0.elapsed().as_secs_f64() * 1000.0;
    (
        entries.len(),
        first_batch_ms.unwrap_or(full_enum_ms),
        full_enum_ms,
        full_plus_sort_ms,
    )
}

fn naive_recursive_search(root: &Path, query_lower: &str) -> (usize, f64, f64) {
    let t0 = Instant::now();
    let mut first_match_ms = None;
    let mut matches = 0usize;
    let mut queue = VecDeque::new();
    queue.push_back(root.to_path_buf());
    while let Some(dir) = queue.pop_front() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            let path = item.path();
            if name.to_ascii_lowercase().contains(query_lower) {
                if first_match_ms.is_none() {
                    first_match_ms = Some(t0.elapsed().as_secs_f64() * 1000.0);
                }
                matches += 1;
            }
            if let Ok(ft) = item.file_type()
                && ft.is_dir()
            {
                queue.push_back(path);
            }
        }
    }
    let total_ms = t0.elapsed().as_secs_f64() * 1000.0;
    (matches, first_match_ms.unwrap_or(total_ms), total_ms)
}

fn main() {
    smol::block_on(async {
        let local = LocalFsProvider::new();
        let gvfs = GvfsProvider::new();
        let sort = SortSpec::default();
        let filter = FilterSpec::default();

        println!("=== Scriba VFS Benchmark (median of {TIMED_RUNS} runs, {WARMUP_RUNS} warmup) ===");
        println!();
        println!(
            "| Entries | Provider | First batch (ms) | Full enum (ms) | Enum + sort (ms) |"
        );
        println!("| ---: | :--- | ---: | ---: | ---: |");

        let mut enum_json = Vec::new();
        for &count in &[1_000usize, 10_000, 50_000] {
            let tmp = TempDir::new().unwrap();
            populate_flat_dir(tmp.path(), count);
            let uri = ScribaUri::from_local_path(tmp.path());

            for (label, key, provider) in [
                ("Scriba LocalFsProvider", "scriba_local", &local as &dyn VfsProvider),
                ("GLib/GIO (GvfsProvider)", "glib_gio", &gvfs as &dyn VfsProvider),
            ] {
                for _ in 0..WARMUP_RUNS {
                    let _ = bench_read_dir(provider, &uri, &sort, &filter).await;
                }
                let mut first_s = Vec::with_capacity(TIMED_RUNS);
                let mut enum_s = Vec::with_capacity(TIMED_RUNS);
                let mut sort_s = Vec::with_capacity(TIMED_RUNS);
                let mut actual = 0usize;
                for _ in 0..TIMED_RUNS {
                    let (n, f, e, s) = bench_read_dir(provider, &uri, &sort, &filter).await;
                    actual = n;
                    first_s.push(f);
                    enum_s.push(e);
                    sort_s.push(s);
                }
                let first_m = median_ms(&mut first_s);
                let enum_m = median_ms(&mut enum_s);
                let sort_m = median_ms(&mut sort_s);
                println!(
                    "| {actual:>7} | {label:<23} | {first_m:>16.2} | {enum_m:>14.2} | {sort_m:>16.2} |"
                );
                enum_json.push(format!(
                    "    {{\"count\": {actual}, \"provider\": \"{key}\", \"first_batch_ms\": {first_m:.3}, \"full_enum_ms\": {enum_m:.3}, \"enum_plus_sort_ms\": {sort_m:.3}}}"
                ));
            }
        }

        // Recursive search benchmark on 10,000 main files + 2,000 noise files.
        let nested_tmp = TempDir::new().unwrap();
        let (main_files, noise_files) = populate_nested_tree(nested_tmp.path());
        let nested_uri = ScribaUri::from_local_path(nested_tmp.path());
        let query = "needle";

        for _ in 0..WARMUP_RUNS {
            let rx = local.search_recursive(&nested_uri, query, false);
            while rx.recv().await.is_ok() {}
            let _ = naive_recursive_search(nested_tmp.path(), query);
        }

        let mut scriba_first = Vec::with_capacity(TIMED_RUNS);
        let mut scriba_total = Vec::with_capacity(TIMED_RUNS);
        let mut scriba_matches = 0usize;
        for _ in 0..TIMED_RUNS {
            let t0 = Instant::now();
            let rx = local.search_recursive(&nested_uri, query, false);
            let mut first = None;
            let mut count = 0usize;
            while let Ok(batch_res) = rx.recv().await {
                let batch = batch_res.unwrap();
                if first.is_none() && !batch.is_empty() {
                    first = Some(t0.elapsed().as_secs_f64() * 1000.0);
                }
                count += batch.len();
            }
            let total = t0.elapsed().as_secs_f64() * 1000.0;
            scriba_matches = count;
            scriba_first.push(first.unwrap_or(total));
            scriba_total.push(total);
        }

        let mut naive_first = Vec::with_capacity(TIMED_RUNS);
        let mut naive_total = Vec::with_capacity(TIMED_RUNS);
        let mut naive_matches = 0usize;
        for _ in 0..TIMED_RUNS {
            let (m, f, t) = naive_recursive_search(nested_tmp.path(), query);
            naive_matches = m;
            naive_first.push(f);
            naive_total.push(t);
        }

        let sf_m = median_ms(&mut scriba_first);
        let st_m = median_ms(&mut scriba_total);
        let nf_m = median_ms(&mut naive_first);
        let nt_m = median_ms(&mut naive_total);

        println!();
        println!(
            "=== Recursive Search ({main_files} files + {noise_files} noise in node_modules/.git, query=\"{query}\") ==="
        );
        println!(
            "| Strategy | Matches | First match (ms) | Total (ms) |"
        );
        println!("| :--- | ---: | ---: | ---: |");
        println!("| Scriba search_recursive (skips noise) | {scriba_matches:>7} | {sf_m:>16.2} | {st_m:>10.2} |");
        println!("| Naive recursive fs::read_dir          | {naive_matches:>7} | {nf_m:>16.2} | {nt_m:>10.2} |");

        // Graph View scan benchmark on Scriba repo + 10k nested tree.
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .unwrap()
            .to_path_buf();
        let repo_uri = ScribaUri::from_local_path(&repo_root);
        let mut graph_json = Vec::new();
        println!();
        println!("=== Graph View Scan (depth=2, max_nodes=220) ===");
        println!("| Target | Nodes | Truncated | Scan (ms) |");
        println!("| :--- | ---: | :--- | ---: |");

        for (label, key, target_uri) in [
            ("Scriba repository", "scriba_repo", &repo_uri),
            ("10k nested tree", "nested_10k", &nested_uri),
        ] {
            for _ in 0..WARMUP_RUNS {
                let _ = local.scan_graph(target_uri, 2, 220, false, true).await;
            }
            let mut times = Vec::with_capacity(TIMED_RUNS);
            let mut nodes = 0usize;
            let mut truncated = false;
            for _ in 0..TIMED_RUNS {
                let t0 = Instant::now();
                let snap = local
                    .scan_graph(target_uri, 2, 220, false, true)
                    .await
                    .unwrap()
                    .unwrap();
                times.push(t0.elapsed().as_secs_f64() * 1000.0);
                nodes = snap.nodes.len();
                truncated = snap.truncated;
            }
            let med = median_ms(&mut times);
            println!("| {label:<17} | {nodes:>5} | {truncated:<9} | {med:>9.2} |");
            graph_json.push(format!(
                "    {{\"target\": \"{key}\", \"nodes\": {nodes}, \"truncated\": {truncated}, \"scan_ms\": {med:.3}}}"
            ));
        }

        println!();
        println!("BENCH_VFS_JSON_BEGIN");
        println!("{{");
        println!("  \"enumeration\": [");
        println!("{}", enum_json.join(",\n"));
        println!("  ],");
        println!("  \"search\": {{");
        println!("    \"main_files\": {main_files},");
        println!("    \"noise_files\": {noise_files},");
        println!("    \"scriba\": {{\"matches\": {scriba_matches}, \"first_match_ms\": {sf_m:.3}, \"total_ms\": {st_m:.3}}},");
        println!("    \"naive\": {{\"matches\": {naive_matches}, \"first_match_ms\": {nf_m:.3}, \"total_ms\": {nt_m:.3}}}");
        println!("  }},");
        println!("  \"graph_scan\": [");
        println!("{}", graph_json.join(",\n"));
        println!("  ]");
        println!("}}");
        println!("BENCH_VFS_JSON_END");
    });
}
