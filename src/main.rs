use std::{env, process::ExitCode};
use swiftdb::Database;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("swiftdb: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: swiftdb <database-file> <command> [arguments]")?;
    let command = args
        .next()
        .ok_or("usage: swiftdb <database-file> <command> [arguments]")?;
    let database = Database::open(path)?;

    match command.as_str() {
        "insert" | "replace" => {
            let collection = required(&mut args, "collection name")?;
            let id = required(&mut args, "document ID")?;
            let json = required(&mut args, "JSON document")?;
            let value: serde_json::Value = serde_json::from_str(&json)?;
            let collection = database.collection(collection)?;
            if command == "insert" {
                collection.insert(&id, &value)?;
            } else {
                collection.replace(&id, &value)?;
            }
            println!("stored {}/{}", collection.name(), id);
        }
        "get" => {
            let collection = required(&mut args, "collection name")?;
            let id = required(&mut args, "document ID")?;
            match database
                .collection(collection)?
                .get::<serde_json::Value>(&id)?
            {
                Some(value) => println!("{}", serde_json::to_string_pretty(&value)?),
                None => {
                    println!("null");
                    return Err(format!("document '{id}' not found").into());
                }
            }
        }
        "delete" => {
            let collection = required(&mut args, "collection name")?;
            let id = required(&mut args, "document ID")?;
            println!("{}", database.collection(collection)?.delete(&id)?);
        }
        "list" => {
            let collection = required(&mut args, "collection name")?;
            for (id, value) in database
                .collection(collection)?
                .find_all::<serde_json::Value>()?
            {
                println!("{}\t{}", id, serde_json::to_string(&value)?);
            }
        }
        "find" => {
            let collection = required(&mut args, "collection name")?;
            let field = required(&mut args, "field name")?;
            let json = required(&mut args, "JSON value")?;
            let value: serde_json::Value = serde_json::from_str(&json)?;
            for (id, document) in database.collection(collection)?.find_by(&field, &value)? {
                println!("{}\t{}", id, serde_json::to_string(&document)?);
            }
        }
        _ => return Err(format!("unknown command '{command}'").into()),
    }
    Ok(())
}

fn required(
    args: &mut impl Iterator<Item = String>,
    field: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    args.next().ok_or_else(|| format!("missing {field}").into())
}
