use criterion::{BatchSize, Criterion, Throughput, black_box, criterion_group, criterion_main};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::env;
use swiftdb::{Collection, Database};
use tempfile::{Builder, TempDir};

const SINGLE_WRITE_BATCH: usize = 32;
const TRANSACTION_WRITE_BATCH: usize = 1_000;
const READ_BATCH: usize = 1_000;
const INSERT_SQL: &str = "INSERT INTO documents (id, payload) VALUES (?1, ?2)";
const SELECT_SQL: &str = "SELECT payload FROM documents WHERE id = ?1";

#[derive(Debug, Deserialize, Serialize)]
struct Document {
    sequence: u64,
    active: bool,
    payload: String,
}

fn documents(count: usize) -> Vec<(String, Document)> {
    (0..count)
        .map(|sequence| {
            (
                format!("doc-{sequence:08}"),
                Document {
                    sequence: sequence as u64,
                    active: sequence % 2 == 0,
                    payload: "x".repeat(256),
                },
            )
        })
        .collect()
}

fn benchmark_directory() -> TempDir {
    Builder::new()
        .prefix("swiftdb-bench-")
        .tempdir_in(env::current_dir().unwrap())
        .unwrap()
}

fn open_swiftdb() -> (TempDir, Database, Collection) {
    let directory = benchmark_directory();
    let database = Database::open(directory.path().join("benchmark.swdb")).unwrap();
    let collection = database.collection("documents").unwrap();
    (directory, database, collection)
}

fn open_sqlite() -> (TempDir, Connection) {
    let directory = benchmark_directory();
    let connection = Connection::open(directory.path().join("benchmark.sqlite")).unwrap();
    connection
        .pragma_update(None, "journal_mode", "DELETE")
        .unwrap();
    connection
        .pragma_update(None, "synchronous", "FULL")
        .unwrap();
    connection
        .execute_batch(
            "CREATE TABLE documents (
                id TEXT PRIMARY KEY NOT NULL,
                payload TEXT NOT NULL
            ) WITHOUT ROWID;",
        )
        .unwrap();
    drop(connection.prepare_cached(INSERT_SQL).unwrap());
    drop(connection.prepare_cached(SELECT_SQL).unwrap());
    (directory, connection)
}

fn durable_single_row_writes(criterion: &mut Criterion) {
    let documents = documents(SINGLE_WRITE_BATCH);
    let mut group = criterion.benchmark_group("durable_single_row_writes");
    group.throughput(Throughput::Elements(SINGLE_WRITE_BATCH as u64));

    // Return the setup objects so database teardown happens outside the timer.
    group.bench_function("SwiftDB", |bencher| {
        bencher.iter_batched(
            open_swiftdb,
            |setup| {
                for (id, document) in &documents {
                    setup.2.insert(id, document).unwrap();
                }
                black_box(setup)
            },
            BatchSize::PerIteration,
        );
    });

    group.bench_function("SQLite", |bencher| {
        bencher.iter_batched(
            open_sqlite,
            |setup| {
                let mut statement = setup.1.prepare_cached(INSERT_SQL).unwrap();
                for (id, document) in &documents {
                    let payload = serde_json::to_string(document).unwrap();
                    statement.execute(params![id.as_str(), payload]).unwrap();
                }
                drop(statement);
                black_box(setup)
            },
            BatchSize::PerIteration,
        );
    });

    group.finish();
}

fn transactional_writes(criterion: &mut Criterion) {
    let documents = documents(TRANSACTION_WRITE_BATCH);
    let mut group = criterion.benchmark_group("transactional_writes");
    group.throughput(Throughput::Elements(TRANSACTION_WRITE_BATCH as u64));

    group.bench_function("SwiftDB", |bencher| {
        bencher.iter_batched(
            open_swiftdb,
            |setup| {
                setup
                    .1
                    .transaction(|transaction| {
                        for (id, document) in &documents {
                            setup.2.insert_in(transaction, id, document)?;
                        }
                        Ok(())
                    })
                    .unwrap();
                black_box(setup)
            },
            BatchSize::PerIteration,
        );
    });

    group.bench_function("SQLite", |bencher| {
        bencher.iter_batched(
            open_sqlite,
            |mut setup| {
                let transaction = setup
                    .1
                    .transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap();
                {
                    let mut statement = transaction.prepare_cached(INSERT_SQL).unwrap();
                    for (id, document) in &documents {
                        let payload = serde_json::to_string(document).unwrap();
                        statement.execute(params![id.as_str(), payload]).unwrap();
                    }
                }
                transaction.commit().unwrap();
                black_box(setup)
            },
            BatchSize::PerIteration,
        );
    });

    group.finish();
}

fn seed_swiftdb(documents: &[(String, Document)]) -> (TempDir, Database, Collection) {
    let (directory, database, collection) = open_swiftdb();
    database
        .transaction(|transaction| {
            for (id, document) in documents {
                collection.insert_in(transaction, id, document)?;
            }
            Ok(())
        })
        .unwrap();
    (directory, database, collection)
}

fn seed_sqlite(documents: &[(String, Document)]) -> (TempDir, Connection) {
    let (directory, mut connection) = open_sqlite();
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    {
        let mut statement = transaction.prepare_cached(INSERT_SQL).unwrap();
        for (id, document) in documents {
            let payload = serde_json::to_string(document).unwrap();
            statement.execute(params![id.as_str(), payload]).unwrap();
        }
    }
    transaction.commit().unwrap();
    (directory, connection)
}

fn warm_reads(criterion: &mut Criterion) {
    let documents = documents(READ_BATCH);
    let mut group = criterion.benchmark_group("warm_reads");
    group.throughput(Throughput::Elements(READ_BATCH as u64));

    group.bench_function("SwiftDB", |bencher| {
        let (_directory, _database, collection) = seed_swiftdb(&documents);
        for (id, _) in &documents {
            black_box(collection.get::<Document>(id).unwrap().unwrap());
        }
        bencher.iter(|| {
            for (id, _) in &documents {
                black_box(collection.get::<Document>(black_box(id)).unwrap().unwrap());
            }
        });
    });

    group.bench_function("SQLite", |bencher| {
        let (_directory, connection) = seed_sqlite(&documents);
        let mut statement = connection.prepare_cached(SELECT_SQL).unwrap();
        for (id, _) in &documents {
            let _: String = statement
                .query_row([id.as_str()], |row| row.get(0))
                .unwrap();
        }
        bencher.iter(|| {
            for (id, _) in &documents {
                let payload: String = statement
                    .query_row([black_box(id.as_str())], |row| row.get(0))
                    .unwrap();
                black_box(serde_json::from_str::<Document>(&payload).unwrap());
            }
        });
    });

    group.finish();
}

fn benchmarks(criterion: &mut Criterion) {
    eprintln!(
        "SwiftDB crate {}; SQLite {}",
        env!("CARGO_PKG_VERSION"),
        rusqlite::version()
    );
    durable_single_row_writes(criterion);
    transactional_writes(criterion);
    warm_reads(criterion);
}

criterion_group!(benches, benchmarks);
criterion_main!(benches);
