//! A small HTTP server exposing FHIR `$validate` (no external dependencies).
//!
//! POST /$validate                body: a resource (JSON or XML), or a Parameters
//! POST /{type}/$validate         resource with `resource` and optional `profile`.
//!   ?profile=<url>               validate against a profile as well
//! GET  /metadata                 a minimal CapabilityStatement
//! GET  /health                   "ok"

use crate::setup::{build_context, parse_opts, tx_client, HELP};
use kiln::json::{arr, obj, s, Json};
use kiln::validator::Validator;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;

pub fn serve(args: &[String]) -> ExitCode {
    let o = match parse_opts(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    let ctx = match build_context(&o) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let mut v = Validator::with_options(Arc::new(ctx), o.vopts.clone());
    if let Some(tx) = tx_client(&o) {
        v = v.with_terminology(tx);
    }
    let v = Arc::new(v);
    let addr = format!("0.0.0.0:{}", o.port);
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: cannot listen on {addr}: {e}");
            return ExitCode::from(2);
        }
    };
    // Exit promptly on SIGINT/SIGTERM (as PID 1 in a container there is no default handler).
    let _ = ctrlc::set_handler(|| std::process::exit(0));
    eprintln!("kiln serving FHIR $validate on http://{addr}/$validate");
    for stream in listener.incoming().flatten() {
        let v = v.clone();
        std::thread::spawn(move || {
            let _ = handle(stream, &v);
        });
    }
    ExitCode::SUCCESS
}

fn handle(mut stream: TcpStream, v: &Validator) -> std::io::Result<()> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let mut content_length = 0usize;
    let mut accept_xml = false;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            content_length = v.trim().parse().unwrap_or(0);
        }
        if lower.starts_with("accept:") && lower.contains("xml") && !lower.contains("json") {
            accept_xml = true;
        }
    }
    if content_length > 64 * 1024 * 1024 {
        return respond(&mut stream, 413, "text/plain", "payload too large");
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body)?;
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let path = path.replace("%24", "$");
    let _ = accept_xml;
    match (method.as_str(), path.as_str()) {
        ("GET", "/health") => respond(&mut stream, 200, "text/plain", "ok"),
        ("GET", "/metadata") => {
            let cs = obj(vec![
                ("resourceType", s("CapabilityStatement")),
                ("status", s("active")),
                ("kind", s("instance")),
                ("fhirVersion", s(&v.ctx.fhir_version)),
                ("format", arr(vec![s("json"), s("xml")])),
                (
                    "software",
                    obj(vec![
                        ("name", s("Kiln")),
                        ("version", s(env!("CARGO_PKG_VERSION"))),
                    ]),
                ),
                (
                    "rest",
                    arr(vec![obj(vec![
                        ("mode", s("server")),
                        (
                            "operation",
                            arr(vec![obj(vec![
                                ("name", s("validate")),
                                (
                                    "definition",
                                    s("http://hl7.org/fhir/OperationDefinition/Resource-validate"),
                                ),
                            ])]),
                        ),
                    ])]),
                ),
            ]);
            respond(
                &mut stream,
                200,
                "application/fhir+json",
                &cs.to_string_pretty(),
            )
        }
        ("POST", p) if p.ends_with("/$validate") => {
            let text = String::from_utf8_lossy(&body).to_string();
            let mut profiles: Vec<String> = query
                .split('&')
                .filter_map(|kv| kv.strip_prefix("profile="))
                .map(url_decode)
                .collect();
            let mut resource_text = text.clone();
            // Parameters wrapper
            if let Ok(j) = kiln::json::parse(&text) {
                if j.str_at("resourceType") == Some("Parameters") {
                    for p in kiln::context::list(&j, "parameter") {
                        match p.str_at("name") {
                            Some("resource") => {
                                if let Some(r) = p.get("resource") {
                                    resource_text = r.to_string_compact();
                                }
                            }
                            Some("profile") => {
                                if let Some(u) = p.str_at("valueUri").or(p.str_at("valueCanonical"))
                                {
                                    profiles.push(u.to_string());
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            let mut all = v.opts.profiles.clone();
            all.extend(profiles);
            let out = v.validate_text_with(&resource_text, &all);
            let status = 200;
            respond(
                &mut stream,
                status,
                "application/fhir+json",
                &out.to_json().to_string_pretty(),
            )
        }
        ("GET", "/") => respond(
            &mut stream,
            200,
            "text/plain",
            "Kiln FHIR validator. POST a resource to /$validate\n",
        ),
        _ => {
            let oo: Json = obj(vec![
                ("resourceType", s("OperationOutcome")),
                (
                    "issue",
                    arr(vec![obj(vec![
                        ("severity", s("error")),
                        ("code", s("not-supported")),
                        (
                            "details",
                            obj(vec![(
                                "text",
                                s(&format!("{method} {path} is not supported")),
                            )]),
                        ),
                    ])]),
                ),
            ]);
            respond(
                &mut stream,
                404,
                "application/fhir+json",
                &oo.to_string_pretty(),
            )
        }
    }
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn respond(stream: &mut TcpStream, status: u16, ctype: &str, body: &str) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Error",
    };
    write!(stream, "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\nAccess-Control-Allow-Origin: *\r\n\r\n{body}", body.len())?;
    stream.flush()
}
