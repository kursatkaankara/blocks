//! `blocks mcp`: the agent commands as Model Context Protocol tools over stdin and stdout.
//!
//! Every tool runs the same executable with `--json`, so both ways of working behave the same.

use std::io::{BufRead, Write};
use std::process::{Command, Stdio};

use crate::json::Json;

struct Tool {
    name: &'static str,
    description: &'static str,
    /// Name, description, and whether it is required. Names ending in `?` are switches.
    params: &'static [(&'static str, &'static str, bool)],
}

const FILE: (&str, &str, bool) = ("file", "path of the `.blk` file, relative to the server's working directory", true);

const TOOLS: &[Tool] = &[
    Tool {
        name: "guide",
        description: "The whole Blocks language and every built-in function on one page. Read it once before writing Blocks code.",
        params: &[],
    },
    Tool {
        name: "map",
        description: "List the blocks of a file: IDs, signatures, contracts, hashes, dependencies.",
        params: &[FILE],
    },
    Tool {
        name: "inspect",
        description: "Show one block with the types and signatures it needs, its callers, and its tests.",
        params: &[FILE, ("block", "block ID such as `fn:name` or `type:Name`", true)],
    },
    Tool {
        name: "patch",
        description: "Replace or insert complete blocks. The file changes only if types, tests, contracts, and generated inputs all pass; mechanical mistakes are repaired first. Send a change together with its tests.",
        params: &[
            FILE,
            ("code", "one or more complete blocks; leave out together with `delete?`", false),
            ("block", "ID of the block to delete, rename, or guard with `expect_hash`", false),
            ("expect_hash", "refuse if the block has changed since this hash was read", false),
            ("delete?", "delete `block`", false),
            ("rename?", "let `code` give `block` a new name", false),
            ("strict?", "also refuse warnings and untested behaviour", false),
            ("dry_run?", "verify without writing", false),
        ],
    },
    Tool {
        name: "verify",
        description: "Check types, run tests, try generated inputs, and look for behaviour that no test pins down. `next_action` says what to do.",
        params: &[FILE, ("strict?", "also fail on warnings and untested behaviour", false)],
    },
    Tool {
        name: "fix",
        description: "Repair mistakes in a file that have a single sensible correction, and report what is left.",
        params: &[FILE],
    },
    Tool {
        name: "audit",
        description: "Capabilities, contracts, and untested functions of a file, for a reviewer.",
        params: &[FILE],
    },
];

/// Serves requests, one JSON-RPC message per line, until stdin closes.
pub fn serve() -> std::io::Result<()> {
    let mut stdout = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(answer) = answer(&line, &call) {
            stdout.write_all((answer.to_string_compact() + "\n").as_bytes())?;
            stdout.flush()?;
        }
    }
    Ok(())
}

type Caller<'c> = &'c dyn Fn(&str, &Json) -> Result<String, String>;

/// The response to one message, or `None` for notifications.
fn answer(line: &str, call: Caller) -> Option<Json> {
    let error = |id: Json, code: i64, message: String| {
        let e = Json::obj(vec![("code", Json::Int(code)), ("message", Json::Str(message))]);
        Json::obj(vec![("jsonrpc", Json::str("2.0")), ("id", id), ("error", e)])
    };
    let request = match Json::parse(line) {
        Ok(r) => r,
        Err(e) => return Some(error(Json::Null, -32700, e)),
    };
    let id = request.get("id")?.clone();
    let nothing = Json::Obj(Vec::new());
    let params = request.get("params").unwrap_or(&nothing);
    let result = match request.get("method").and_then(Json::as_str).unwrap_or("") {
        "initialize" => {
            let version = params.get("protocolVersion").and_then(Json::as_str).unwrap_or("2025-06-18");
            Json::obj(vec![
                ("protocolVersion", Json::str(version)),
                ("capabilities", Json::obj(vec![("tools", nothing.clone())])),
                (
                    "serverInfo",
                    Json::obj(vec![("name", Json::str("blocks")), ("version", Json::str(env!("CARGO_PKG_VERSION")))]),
                ),
                (
                    "instructions",
                    Json::str("Tools for writing Blocks (`.blk`) programs. Read `guide` first. Then: `map` or `inspect`, `patch` with the change and its tests, follow `next_action` until `ok` is true, and finish with a strict `verify`."),
                ),
            ])
        }
        "ping" => nothing,
        "tools/list" => Json::obj(vec![("tools", Json::Arr(TOOLS.iter().map(describe).collect()))]),
        "tools/call" => {
            let name = params.get("name").and_then(Json::as_str).unwrap_or("");
            let (text, failed) = match call(name, params.get("arguments").unwrap_or(&nothing)) {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            };
            let content = Json::obj(vec![("type", Json::str("text")), ("text", Json::Str(text))]);
            Json::obj(vec![("content", Json::Arr(vec![content])), ("isError", Json::Bool(failed))])
        }
        other => return Some(error(id, -32601, format!("unknown method `{other}`"))),
    };
    Some(Json::obj(vec![("jsonrpc", Json::str("2.0")), ("id", id), ("result", result)]))
}

fn describe(t: &Tool) -> Json {
    let property = |(name, text, _): &(&str, &str, bool)| {
        let kind = if name.ends_with('?') { "boolean" } else { "string" };
        let schema = Json::obj(vec![("type", Json::str(kind)), ("description", Json::str(text.replace("?`", "`")))]);
        (name.trim_end_matches('?').to_string(), schema)
    };
    let required = t.params.iter().filter(|p| p.2).map(|p| p.0);
    let schema = Json::obj(vec![
        ("type", Json::str("object")),
        ("properties", Json::Obj(t.params.iter().map(property).collect())),
        ("required", Json::strs(required)),
    ]);
    Json::obj(vec![
        ("name", Json::str(t.name)),
        ("description", Json::str(t.description)),
        ("inputSchema", schema),
    ])
}

/// The command line for a tool call, and the text for its stdin.
fn command_line(name: &str, arguments: &Json) -> Result<(Vec<String>, String), String> {
    let tool = TOOLS.iter().find(|t| t.name == name).ok_or_else(|| format!("unknown tool `{name}`"))?;
    if let Json::Obj(given) = arguments {
        for (k, _) in given {
            if !tool.params.iter().any(|(p, _, _)| p.trim_end_matches('?') == k) {
                return Err(format!("`{name}` has no parameter `{k}`"));
            }
        }
    }
    let mut args = vec![name.to_string()];
    let mut input = String::new();
    for (param, _, required) in tool.params {
        let key = param.trim_end_matches('?');
        match arguments.get(key) {
            Some(Json::Str(v)) if !param.ends_with('?') => match key {
                "code" => {
                    args.extend(["--from".to_string(), "-".to_string()]);
                    input = v.clone();
                }
                "expect_hash" => args.extend(["--expect-hash".to_string(), v.clone()]),
                _ if v.starts_with('-') => return Err(format!("`{key}` cannot start with `-`")),
                _ => args.push(v.clone()),
            },
            Some(Json::Bool(on)) if param.ends_with('?') => {
                if *on {
                    args.push(format!("--{}", key.replace('_', "-")));
                }
            }
            None | Some(Json::Null) if !required => {}
            _ => {
                let kind = if param.ends_with('?') { "a boolean" } else { "a string" };
                return Err(format!("`{name}` needs `{key}` as {kind}"));
            }
        }
    }
    if name != "guide" {
        args.push("--json".to_string());
    }
    Ok((args, input))
}

fn call(name: &str, arguments: &Json) -> Result<String, String> {
    let (args, input) = command_line(name, arguments)?;
    let run = || -> std::io::Result<std::process::Output> {
        let mut child = Command::new(std::env::current_exe()?)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            // A command that rejects its arguments closes the pipe early.
            let _ = stdin.write_all(input.as_bytes());
        }
        child.wait_with_output()
    };
    let out = run().map_err(|e| format!("cannot run `blocks {name}`: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    // Code 1 means that the program has problems: a normal answer.
    match out.status.code() {
        Some(0 | 1) if !text.is_empty() => Ok(text),
        _ => Err(text + &String::from_utf8_lossy(&out.stderr)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(line: &str) -> String {
        let call = |name: &str, args: &Json| command_line(name, args).map(|(a, i)| format!("{}|{i}", a.join(" ")));
        answer(line, &call).map_or(String::new(), |a| a.to_string_compact())
    }

    #[test]
    fn messages_are_answered_as_the_protocol_says() {
        assert!(ask(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#)
            .contains(r#""protocolVersion": "2025-03-26""#));
        assert_eq!(ask(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#), "");
        assert!(ask(r#"{"jsonrpc":"2.0","id":"x","method":"nope"}"#).contains("-32601"));
        assert!(ask("{oops").contains("-32700"));
        let tools = ask(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
        assert!(tools.contains(r#""name": "patch""#) && !tools.contains('?'), "{tools}");
    }

    #[test]
    fn tool_calls_become_command_lines() {
        let call = |args: &str| ask(&format!(r#"{{"id":1,"method":"tools/call","params":{{"name":"patch","arguments":{args}}}}}"#));
        let r = call(r#"{"file":"a.blk","code":"fn f()\nend","strict":true,"dry_run":false}"#);
        assert!(r.contains(r#"patch a.blk --from - --strict --json|fn f()\nend"#), "{r}");
        for (bad, why) in [
            (r#"{"code":"x"}"#, "needs `file`"),
            (r#"{"file":"--delete"}"#, "cannot start with"),
            (r#"{"file":"a.blk","sorce":"x"}"#, "no parameter `sorce`"),
            (r#"{"file":"a.blk","strict":"yes"}"#, "as a boolean"),
        ] {
            let r = call(bad);
            assert!(r.contains(why) && r.contains(r#""isError": true"#), "{r}");
        }
    }
}
