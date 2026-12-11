use super::*;

fn envelope(mode: &str, input: Value, files: [&[u8]; 2]) -> Value {
    json!({
        "pluginId": PLUGIN, "sceneId": "fixture", "capabilityId": format!("{PREFIX}{mode}"),
        "commandId": null, "resourceInputProfile": INPUT, "resourceOutputProfile": OUTPUT,
        "input": input,
        "resources": files.iter().enumerate().map(|(i, file)| json!({
            "index":i,"resourceId":format!("fixture-{i}"),"mimeType":"application/octet-stream",
            "byteLength":file.len(),"contentVersion":"0".repeat(64)
        })).collect::<Vec<_>>()
    })
}

fn run(env: &Value, files: [&[u8]; 2]) -> Result<Output, Failure> {
    execute(&serde_json::to_vec(env).unwrap(), |index, size| {
        assert_eq!(size, files[index].len());
        Ok(files[index].to_vec())
    })
}

#[test]
fn left_and_inner_keep_order_duplicates_collisions_and_integer_precision() {
    let left = "key,value\nname,one\nmiss,two\nname,three\n";
    let right = concat!(
        r#"[{"key":"name","value":18446744073709551615},"#,
        r#"{"key":"name","value":-9223372036854775808},"#,
        r#"{"key":"only-right","value":7}]"#,
    );
    let files = [left.as_bytes(), right.as_bytes()];
    let input =
        json!({"leftFormat":"csv","rightFormat":"json","leftKey":" key ", "rightKey":"key"});
    let left = run(&envelope("left", input.clone(), files), files).unwrap();
    let inner = run(&envelope("inner", input, files), files).unwrap();
    assert_eq!(
        left.summary["sourceByteCounts"],
        json!([files[0].len(), files[1].len()])
    );
    assert_eq!(left.summary["outputRows"], 5);
    assert_eq!(inner.summary["outputRows"], 4);
    assert_eq!(left.summary["jsonBytes"], left.json.len());
    assert_eq!(left.summary["csvBytes"], left.csv.len());
    assert!(left.summary["text"].as_str().unwrap().contains("重复键"));
    assert_eq!(
        left.csv,
        concat!(
            "key,value,key_right1,value_right1\n",
            "name,one,name,18446744073709551615\nname,one,name,-9223372036854775808\n",
            "miss,two,,\nname,three,name,18446744073709551615\nname,three,name,-9223372036854775808\n"
        )
    );
    let dataset: Value = serde_json::from_slice(&left.json).unwrap();
    assert_eq!(dataset["rows"][0][3].as_u64(), Some(u64::MAX));
    assert_eq!(dataset["rows"][1][3].as_i64(), Some(i64::MIN));
    assert!(dataset["rows"][2][3].is_null());
}

#[test]
fn two_large_mixed_inputs_create_two_new_outputs_and_keep_append_and_columns() {
    let rows = (0..160)
        .map(|i| (format!("id-{i}"), "表格样例".repeat(8)))
        .collect::<Vec<_>>();
    let mut left = String::from("id\tvalue\n");
    for (id, value) in &rows {
        left.push_str(&format!("{id}\t{value}\n"));
    }
    let right = json!({"headers":["value","id"], "rows":rows.iter().map(|(id,value)| json!([value,id])).collect::<Vec<_>>()});
    let right = serde_json::to_vec(&right).unwrap();
    let files = [left.as_bytes(), right.as_slice()];
    assert!(
        files
            .iter()
            .all(|file| file.len() > 8192 && file.len() <= FILE_BYTES)
    );
    let input = json!({"leftFormat":"tsv","rightFormat":"json"});
    let append = run(&envelope("append", input.clone(), files), files).unwrap();
    let columns = run(&envelope("columns", input, files), files).unwrap();
    assert!(append.csv.starts_with("id,value\nid-0,"));
    assert!(
        columns
            .csv
            .starts_with("id,value,value_right1,id_right1\nid-0,")
    );
    assert_eq!(append.summary["outputRows"], 320);
    assert_eq!(columns.summary["outputRows"], 160);
    assert!(columns.csv.len() > 8192);
    assert!(columns.json.len() > 8192);
}

#[test]
fn zero_matches_keep_result_headers() {
    let files = [
        b"key,value\nfirst,1\n".as_slice(),
        b"key\tother\nsecond\t2\n".as_slice(),
    ];
    let input = json!({"leftFormat":"csv","rightFormat":"tsv"});
    let result = run(&envelope("inner", input, files), files).unwrap();
    assert_eq!(result.csv, "key,value,key_right1,other\n");
    let dataset: Value = serde_json::from_slice(&result.json).unwrap();
    assert_eq!(
        dataset["headers"],
        json!(["key", "value", "key_right1", "other"])
    );
    assert_eq!(dataset["rows"], json!([]));
}

#[test]
fn refuses_wrong_resource_identity_type_or_bounds_before_read() {
    let files = [b"key\nfirst\n".as_slice(), b"key\nsecond\n".as_slice()];
    let input = json!({"leftFormat":"csv","rightFormat":"csv"});
    let base = envelope("left", input, files);
    for (field, replacement, expected) in [
        ("byteLength", json!(FILE_BYTES + 1), LIMIT),
        ("index", json!(1), RESOURCE),
        ("contentVersion", json!("bad"), RESOURCE),
        ("resourceId", json!("fixture-1"), RESOURCE),
        ("mimeType", json!("image/png"), RESOURCE),
    ] {
        let mut bad = base.clone();
        bad["resources"][0][field] = replacement;
        let result = execute(&serde_json::to_vec(&bad).unwrap(), |_, _| {
            panic!("must not read an unapproved or oversized snapshot")
        });
        assert_eq!(result.err(), Some(expected));
    }
    let mut bad = base;
    bad["input"]["leftKey"] = json!("界".repeat(KEY_BYTES / 3 + 1));
    let result = execute(&serde_json::to_vec(&bad).unwrap(), |_, _| {
        panic!("must reject options first")
    });
    assert_eq!(result.err(), Some(REQUEST));
    assert_eq!(response(Err(LIMIT))["error"]["code"], "INPUT_TOO_LARGE");
}
