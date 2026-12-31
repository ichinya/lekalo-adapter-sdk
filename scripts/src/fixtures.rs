//! Synthetic corpus recipes. Wire cases are compact sorted JSON or literal
//! bytes. Semantic documents deliberately retain the author's member order.
use super::*;
use std::collections::BTreeMap;
type Files = BTreeMap<String, Vec<u8>>;
const INPUT: &str = "scripts/fixtures";

fn recipes(name: &str) -> Result<Vec<V>> {
    read(&format!("{INPUT}/{name}.jsonl"))?
        .lines()
        .enumerate()
        .map(|(i, s)| serde_json::from_str(s).with_context(|| format!("{name} line {}", i + 1)))
        .collect()
}
fn expand(value: &mut V, refs: &V) -> Result<()> {
    if let Some(key) = value["$ref"].as_str() {
        *value = refs
            .get(key)
            .with_context(|| format!("unknown fixture {key}"))?
            .clone();
    } else if let Some(count) = value["count"]
        .as_u64()
        .filter(|_| value.get("$repeat").is_some() || value.get("$string").is_some())
    {
        ensure!(count <= 100_000, "unbounded repetition");
        if let Some(s) = value["$string"].as_str() {
            *value = json!(s.repeat(count as usize));
        } else {
            let template = value["$repeat"].to_string();
            let mut items = Vec::new();
            for i in 0..count {
                items.push(serde_json::from_str(
                    &template.replace("$i", &i.to_string()),
                )?);
            }
            *value = V::Array(items);
        }
    } else {
        match value {
            V::Object(o) => {
                for child in o.values_mut() {
                    expand(child, refs)?;
                }
            }
            V::Array(a) => {
                for child in a {
                    expand(child, refs)?;
                }
            }
            _ => (),
        }
    }
    Ok(())
}

fn patch(base: &V, changes: &V) -> Result<V> {
    let mut out = base.clone();
    for (path, value) in changes.as_object().context("missing patch")? {
        let (parent, key) = path.rsplit_once('/').context("invalid patch")?;
        let key = key.replace("~1", "/").replace("~0", "~");
        let target = out
            .pointer_mut(parent)
            .with_context(|| format!("missing parent {parent}"))?;
        if value["$remove"] == true {
            ensure!(
                target
                    .as_object_mut()
                    .and_then(|o| o.shift_remove(&key))
                    .is_some(),
                "missing field {path}"
            );
        } else if let Some(obj) = target.as_object_mut() {
            obj.insert(key, value.clone());
        } else {
            *target
                .get_mut(key.parse::<usize>()?)
                .context("missing index")? = value.clone();
        }
    }
    Ok(out)
}

fn wire(row: &V, bases: &V, files: &Files) -> Result<Vec<u8>> {
    if let Some(s) = row["raw"].as_str() {
        return Ok(s.as_bytes().to_vec());
    }
    if let Some(s) = row["bytes"].as_str() {
        return Ok(hex::decode(s)?);
    }
    if let Some(depth) = row["depth"].as_u64() {
        ensure!(depth <= 10000, "depth limit");
        return Ok(format!(
            "{{\"x\":{}1{}",
            "{\"y\":".repeat(depth as usize),
            "}".repeat(depth as usize + 1)
        )
        .into_bytes());
    }
    if let Some(from) = row["from"].as_str() {
        let bytes = files
            .get(&format!("valid/{from}.json"))
            .context("missing lexical control")?;
        return Ok(std::str::from_utf8(bytes)?
            .replacen(string(&row["replace"][0])?, string(&row["replace"][1])?, 1)
            .into_bytes());
    }
    let mut value = if let Some(base) = row["base"].as_str() {
        patch(bases.get(base).context("unknown base")?, &row["patch"])?
    } else {
        row.get("value").context("missing wire value")?.clone()
    };
    expand(&mut value, &V::Null)?;
    Ok(canonical(&value).into_bytes())
}

fn add(files: &mut Files, path: String, data: Vec<u8>) -> Result<()> {
    local(&path)?;
    ensure!(
        files.insert(path.clone(), data).is_none(),
        "duplicate fixture {path}"
    );
    Ok(())
}
fn case(files: &mut Files, name: &str, value: &V, reason: Option<&str>) -> Result<()> {
    let family = if let Some(reason) = reason {
        add(
            files,
            format!("invalid/r10-{name}.expect.json"),
            canonical(&json!({"stage":"decode","reason":reason})).into_bytes(),
        )?;
        "invalid"
    } else {
        "valid"
    };
    add(
        files,
        format!("{family}/r10-{name}.json"),
        canonical(value).into_bytes(),
    )
}

fn structures(files: &mut Files, bases: &V) -> Result<()> {
    for spec in recipes("structs")? {
        let name = string(&spec["name"])?;
        let key = string(&spec["base"])?;
        let path = string(&spec["path"])?;
        for i in 0..if path.ends_with("/0") { 2 } else { 1 } {
            let mut base = bases[key].clone();
            let mut label = format!("struct-{name}");
            let mut target = path.to_string();
            if let Some(parent) = path.strip_suffix("/0") {
                label.push_str(&format!("-{i}"));
                target = format!("{parent}/{i}");
                if i == 1 && base.pointer(&target).is_none() {
                    let mut sample = base.pointer(path).context("missing sample")?.clone();
                    if name == "span" {
                        sample["id"] = json!(format!("{}-second", string(&sample["id"])?));
                    }
                    base.pointer_mut(parent)
                        .and_then(V::as_array_mut)
                        .context("missing list")?
                        .push(sample);
                }
            }
            let obj = base.pointer(&target).with_context(|| target.clone())?;
            let mut seq = vec![];
            let mut numeric = json!({});
            for field in list(&spec["fields"])? {
                let Some(value) = obj.get(string(field)?) else {
                    break;
                };
                numeric[seq.len().to_string()] = value.clone();
                seq.push(value.clone());
            }
            case(files, &format!("{label}-map"), &base, None)?;
            *base.pointer_mut(&target).unwrap() = V::Array(seq);
            case(files, &format!("{label}-seq"), &base, None)?;
            *base.pointer_mut(&target).unwrap() = numeric;
            case(
                files,
                &format!("{label}-numeric-object"),
                &base,
                Some(string(&spec["reason"])?),
            )?;
        }
    }
    Ok(())
}

fn states(files: &mut Files, bases: &V) -> Result<()> {
    for spec in recipes("states")? {
        let name = string(&spec["name"])?;
        let mut base = bases[string(&spec["base"])?].clone();
        let path = string(&spec["path"])?;
        let mut emit = |label: &str, value: V, valid: bool| {
            *base.pointer_mut(path).with_context(|| path.to_string())? = value;
            case(
                files,
                &format!("state-{name}-{label}"),
                &base,
                (!valid).then_some("shape"),
            )
        };
        for tag in ["unknown", "withheld", "unsupported"] {
            emit(&format!("{tag}-map"), json!({"state":tag}), true)?;
            emit(
                &format!("{tag}-map-null"),
                json!({"state":tag,"value":null}),
                true,
            )?;
            emit(&format!("{tag}-seq"), json!([tag, null]), true)?;
            emit(
                &format!("{tag}-payload"),
                json!({"state":tag,"value":5}),
                false,
            )?;
        }
        let known = &spec["known"];
        let wrong = if known.is_string() {
            json!(5)
        } else {
            json!("not-the-payload-type")
        };
        emit("numeric-object", json!({"0":"unknown","1":null}), false)?;
        for (label, v, valid) in [("known", known, true), ("known-wrong", &wrong, false)] {
            emit(
                &format!("{label}-map"),
                json!({"state":"known","value":v}),
                valid,
            )?;
            emit(&format!("{label}-seq"), json!(["known", v]), valid)?;
        }
    }
    Ok(())
}

fn upgrade(row: &mut V, bases: &V) -> Result<()> {
    let name = string(&row["name"])?;
    let hash = sha(format!("lekalo adapter-sdk fixture request upgrade-{name}"));
    let mut req = json!({
        "operation": row["operation"], "project_root": ".",
        "protocol": row["token"].as_str().unwrap_or("lekalo.target/v1"),
        "protocol_version": row["protocolVersion"],
        "request_id": format!("req-{}", &hash[7..])
    });
    if let Some(limits) = row.get("limits") {
        req["limits"] = limits.clone();
    }
    if row["operation"] == "lint" {
        req["lint_request"] = bases["lint-request"]["lint_request"].clone();
        if let Some(pins) = row["lintPins"].as_object() {
            for (key, value) in pins {
                req["lint_request"]["pins"][key] = value.clone();
            }
        }
        req["target"] = json!("sdk-reference");
    }
    if let Some(change) = row["lexical"].as_array() {
        row["rawRequest"] =
            json!(canonical(&req).replacen(string(&change[0])?, string(&change[1])?, 1));
    } else {
        row["request"] = req;
    }
    Ok(())
}

fn corpus() -> Result<Files> {
    let mut files = Files::new();
    let mut bases = document(&format!("{INPUT}/bases.json"))?;
    for (name, value) in bases.as_object().context("bases")? {
        add(
            &mut files,
            format!("valid/{name}.json"),
            canonical(value).into_bytes(),
        )?;
    }
    for (name, value) in document(&format!("{INPUT}/controls.json"))?
        .as_object()
        .context("controls")?
    {
        bases[name] = value.clone();
    }
    structures(&mut files, &bases)?;
    states(&mut files, &bases)?;
    for family in ["valid", "invalid"] {
        for row in recipes(family)? {
            let name = string(&row["name"])?;
            let bytes = wire(&row, &bases, &files).with_context(|| name.to_string())?;
            add(&mut files, format!("{family}/{name}.json"), bytes)?;
            if family == "invalid" {
                add(
                    &mut files,
                    format!("invalid/{name}.expect.json"),
                    canonical(row.get("expect").context("expectation missing")?).into_bytes(),
                )?;
            }
        }
    }
    let refs = document(&format!("{INPUT}/semantic-inputs.json"))?;
    for family in ["canonical", "semantic", "lifecycle", "security", "upgrade"] {
        for mut row in recipes(family)? {
            let name = string(&row["name"])?.to_owned();
            let compact = row["compact"] == true;
            let value = if family == "upgrade" {
                upgrade(&mut row, &bases)?;
                row
            } else {
                expand(&mut row["value"], &refs)?;
                row["value"].take()
            };
            let mut data = if compact {
                serde_json::to_vec(&value)?
            } else {
                serde_json::to_vec_pretty(&value)?
            };
            data.push(b'\n');
            add(&mut files, format!("{family}/{name}.json"), data)?;
        }
    }
    Ok(files)
}

pub fn run(args: &[&str]) -> Result<V> {
    ensure!(
        matches!(args, [] | ["--check"] | ["--write"]),
        "usage: fixtures [--check|--write]"
    );
    let check = args == ["--check"];
    let files = corpus()?;
    let mut drift = vec![];
    for (file, bytes) in &files {
        let path = Path::new(CORPUS).join(file);
        if fs::read(&path).ok().as_ref() == Some(bytes) {
            continue;
        }
        if check {
            drift.push(file.clone());
        } else {
            write_output(&path, bytes)?;
        }
    }
    if check {
        for dir in names(CORPUS)? {
            let path = format!("{CORPUS}/{dir}");
            if !Path::new(&path).is_dir() {
                continue;
            }
            for name in names(&path)? {
                let key = format!("{dir}/{name}");
                if name.ends_with(".json") && !files.contains_key(&key) {
                    drift.push(key);
                }
            }
        }
        ensure!(drift.is_empty(), "drift: {}", drift.join(", "));
        Ok(json!({"check":true,"files":files.len()}))
    } else {
        Ok(json!({"written":files.len()}))
    }
}
