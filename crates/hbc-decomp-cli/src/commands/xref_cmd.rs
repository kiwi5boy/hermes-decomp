use crate::cli_args::XrefKind;
use crate::helpers::function_name;
use hbc_decomp::analysis::{StringMatch, XrefResult};
use hbc_decomp::{BytecodeFile, BytecodeFormat};
use serde_json::{json, Value};
use std::error::Error;

pub fn run_xref(
    file: &BytecodeFile,
    format: &BytecodeFormat,
    query: &str,
    kind: XrefKind,
    exact: bool,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let mode = if exact {
        StringMatch::Exact
    } else {
        StringMatch::Substring
    };
    let results = match kind {
        XrefKind::String => {
            hbc_decomp::analysis::find_string_xrefs_matching(file, format, query, mode)
        }
        XrefKind::Function => {
            let fid = query.parse::<u32>().map_err(|_| "Invalid function ID")?;
            hbc_decomp::analysis::find_function_refs(file, format, fid)
        }
    };

    if json {
        let doc = xref_json(file, query, kind, &results);
        println!("{}", serde_json::to_string_pretty(&doc)?);
        return Ok(());
    }

    println!("Found {} cross-references for '{}':", results.len(), query);
    for xref in &results {
        let name = function_name(file, xref.function_id).unwrap_or_else(|| "<anonymous>".into());
        let target = string_text(file, xref)
            .map(|s| format!(" {s:?}"))
            .unwrap_or_default();
        println!(
            "  Function {} ({}) at offset {:04x}: {} [{}]{}",
            xref.function_id,
            name,
            xref.offset,
            xref.opcode,
            xref.via.as_str(),
            target
        );
    }
    Ok(())
}

// Every reader of every string: the whole string-reference index in one pass.
pub fn run_xref_all(
    file: &BytecodeFile,
    format: &BytecodeFormat,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let ids: std::collections::HashSet<u32> = (0..file.header.string_count).collect();
    let results = hbc_decomp::analysis::find_string_id_readers(file, format, &ids);
    if json {
        let doc = xref_json(file, "", XrefKind::String, &results);
        println!("{}", serde_json::to_string(&doc)?);
        return Ok(());
    }
    for x in &results {
        println!(
            "{}\t{}\t{:04x}\t{}\t{}",
            x.string_id.unwrap_or(u32::MAX),
            x.function_id,
            x.offset,
            x.opcode,
            x.via.as_str()
        );
    }
    Ok(())
}

fn string_text<'a>(file: &'a BytecodeFile, xref: &XrefResult) -> Option<&'a str> {
    xref.string_id
        .and_then(|id| file.string_at(id))
        .map(|e| e.value.as_str())
}

// The same rows the text listing prints, as a JSON document.
pub fn xref_json(
    file: &BytecodeFile,
    query: &str,
    kind: XrefKind,
    results: &[XrefResult],
) -> Value {
    let kind = match kind {
        XrefKind::String => "string",
        XrefKind::Function => "function",
    };
    let rows: Vec<Value> = results
        .iter()
        .map(|x| {
            json!({
                "function_id": x.function_id,
                "name": function_name(file, x.function_id),
                "offset": x.offset,
                "opcode": x.opcode,
                "via": x.via.as_str(),
                "string_id": x.string_id,
                "string": string_text(file, x),
            })
        })
        .collect();
    json!({
        "query": query,
        "kind": kind,
        "count": results.len(),
        "results": rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_file() -> BytecodeFile {
        let bytes = hbc_decomp::create_minimal(&hbc_decomp::CreateOptions {
            version: 96,
            strings: vec!["global".into()],
            ..Default::default()
        })
        .unwrap();
        BytecodeFile::parse_auto(&bytes).unwrap()
    }

    #[test]
    fn xref_json_lists_every_hit() {
        let file = minimal_file();
        let results = vec![
            XrefResult {
                function_id: 0,
                offset: 4,
                opcode: "GetById".into(),
                via: hbc_decomp::analysis::XrefVia::Operand,
                string_id: Some(0),
            },
            XrefResult {
                function_id: 0,
                offset: 12,
                opcode: "Call".into(),
                via: hbc_decomp::analysis::XrefVia::Operand,
                string_id: None,
            },
        ];
        let doc = xref_json(&file, "global", XrefKind::String, &results);
        let text = serde_json::to_string(&doc).unwrap();
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back["query"], "global");
        assert_eq!(back["kind"], "string");
        assert_eq!(back["count"], 2);
        assert_eq!(back["results"][1]["offset"], 12);
        assert_eq!(back["results"][1]["opcode"], "Call");
        assert_eq!(back["results"][0]["function_id"], 0);
        assert_eq!(back["results"][0]["via"], "operand");
        assert_eq!(back["results"][0]["string"], "global");
    }
}
