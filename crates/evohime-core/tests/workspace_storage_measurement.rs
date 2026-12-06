//! Reproducible storage-size and open-time comparison on synthetic data.

use evohime_local_storage::LocalDatabase;
use std::{fs, time::Instant};

#[test]
fn compare_workspace_storage_before_and_after_split() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let journal_path = directory.path().join("events.db");
    let mut database = LocalDatabase::open(&journal_path).expect("journal opens");
    {
        let transaction = database
            .connection_mut()
            .transaction()
            .expect("transaction");
        transaction.execute("INSERT INTO workspace_index_runs(run_id,workspace_key,generation,status,started_at,scanner_version,chunker_version,tokenizer_version) VALUES('run','workspace',1,'published',1,'scanner','chunker','tokenizer')", []).expect("run stored");
        for i in 0..128 {
            let document = format!("doc-{i}");
            let chunk = format!("chunk-{i}");
            let path = format!("src/file-{i}.rs");
            let content = (0..128)
                .map(|j| format!("function_{i}_{j} returns indexed result; "))
                .collect::<String>();
            transaction.execute("INSERT INTO workspace_documents(document_id,workspace_key,path,generation,language,mime,file_hash,size_bytes,encoding,decode_status,last_modified,indexed_at,status,redaction_status) VALUES(?1,'workspace',?2,1,'rust','text/plain','hash',?3,'utf8','ok',1,1,'active','none')", rusqlite::params![document,path,content.len() as i64]).expect("document stored");
            transaction.execute("INSERT INTO document_chunks(chunk_id,document_id,workspace_key,generation,ordinal,chunk_hash,byte_start,byte_end,parent_context,chunk_text,token_count,byte_count,strategy_version) VALUES(?1,?2,'workspace',1,0,'hash',0,?3,'',?4,1,?3,'v1')", rusqlite::params![chunk,document,content.len() as i64,content]).expect("chunk stored");
            transaction.execute("INSERT INTO workspace_chunks_fts(chunk_text,symbol_normalized,path,parent_context,chunk_id,workspace_key,generation) VALUES(?1,'',?2,'',?3,'workspace',1)", rusqlite::params![content,path,chunk]).expect("search index stored");
        }
        transaction.commit().expect("fixture committed");
    }
    drop(database);
    let legacy_bytes = fs::metadata(&journal_path)
        .expect("legacy journal size")
        .len();
    let started = Instant::now();
    let mut database = LocalDatabase::open(&journal_path).expect("legacy journal reopens");
    let legacy_open_ms = started.elapsed().as_millis();
    let split_started = Instant::now();
    let mut phases = Vec::new();
    database
        .separate_workspace_index_with_progress(
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            |phase, elapsed| phases.push((phase, elapsed.as_millis())),
        )
        .expect("index separates");
    let split_ms = split_started.elapsed().as_millis();
    database
        .compact_if_reclaimable(1)
        .expect("journal compacts");
    drop(database);
    let journal_bytes = fs::metadata(&journal_path).expect("journal size").len();
    let index_path = fs::read_dir(directory.path())
        .expect("directory reads")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("workspace-index-") && name.ends_with(".db"))
        })
        .expect("index file");
    let index_bytes = fs::metadata(index_path).expect("index size").len();
    let started = Instant::now();
    let reopened = LocalDatabase::open(&journal_path).expect("split journal reopens");
    let split_open_ms = started.elapsed().as_millis();
    let count: i64 = reopened
        .connection()
        .query_row("SELECT count(*) FROM workspace_documents", [], |row| {
            row.get(0)
        })
        .expect("index readable");
    assert_eq!(count, 128);
    assert!(
        journal_bytes < legacy_bytes,
        "journal should shrink after index separation and compaction"
    );
    let migrated: i64 = reopened
        .connection()
        .query_row("SELECT count(*) FROM workspace_index_runs", [], |row| {
            row.get(0)
        })
        .expect("index runs readable");
    assert_eq!(migrated, 1);
    println!("workspace_storage_measurement legacy_bytes={legacy_bytes} journal_bytes={journal_bytes} index_bytes={index_bytes} legacy_open_ms={legacy_open_ms} split_open_ms={split_open_ms} split_ms={split_ms} phases_ms={phases:?}");
}
