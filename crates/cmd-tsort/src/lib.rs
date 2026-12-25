use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, json_quote, os_str_bytes};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    #[default]
    Plain,
    Json,
    Dot,
    Mermaid,
}

#[derive(Debug, Default)]
struct Options {
    debug: bool,
    longest: bool,
    quiet: bool,
    unicode: bool,
    format: OutputFormat,
    help: bool,
    file: Option<OsString>,
}

fn print_help() {
    println!("usage: tsort [-dlq] [file]");
    println!();
    println!("ROBUST extensions:");
    println!("  --unicode   Split tokens on all Unicode whitespace (e.g. U+3000)");
    println!("  --json      Output sorted order and detected cycles as JSON");
    println!("  --dot       Output dependency graph in Graphviz DOT format");
    println!("  --mermaid   Output dependency graph in Mermaid flowchart format");
    println!("  --help      Display this help message");
}

fn parse_args(args: &[OsString]) -> Result<Options, ()> {
    let mut opts = Options::default();
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.starts_with(b"--") {
            match bytes.as_ref() {
                b"--help" => {
                    opts.help = true;
                    return Ok(opts);
                }
                b"--unicode" => opts.unicode = true,
                b"--json" => opts.format = OutputFormat::Json,
                b"--dot" => opts.format = OutputFormat::Dot,
                b"--mermaid" => opts.format = OutputFormat::Mermaid,
                _ => return Err(()),
            }
            i += 1;
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            for &ch in &bytes[1..] {
                match ch {
                    b'd' => opts.debug = true,
                    b'l' => opts.longest = true,
                    b'q' => opts.quiet = true,
                    other => {
                        eprintln!("tsort: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    let rest = &args[i..];
    match rest.len() {
        0 => {}
        1 => opts.file = Some(rest[0].clone()),
        _ => return Err(()),
    }

    Ok(opts)
}

fn is_ascii_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

struct Node {
    name: Vec<u8>,
    arcs: Vec<usize>,
    refcnt: usize,
    removed: bool,
    acyclic: bool,
    mark: bool,
    nodest: bool,
}

struct Graph {
    nodes: Vec<Node>,
    index: HashMap<Vec<u8>, usize>,
}

impl Graph {
    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            index: HashMap::new(),
        }
    }

    fn get_or_insert(&mut self, name: Vec<u8>) -> usize {
        if let Some(&id) = self.index.get(&name) {
            return id;
        }
        let id = self.nodes.len();
        self.index.insert(name.clone(), id);
        self.nodes.push(Node {
            name,
            arcs: Vec::new(),
            refcnt: 0,
            removed: false,
            acyclic: false,
            mark: false,
            nodest: false,
        });
        id
    }

    fn add_arc(&mut self, from_name: Vec<u8>, to_name: Vec<u8>) {
        let n1 = self.get_or_insert(from_name);
        if self.nodes[n1].name == to_name {
            return;
        }
        let n2 = self.get_or_insert(to_name);
        if !self.nodes[n1].arcs.contains(&n2) {
            self.nodes[n1].arcs.push(n2);
            self.nodes[n2].refcnt += 1;
        }
    }

    fn remove_node<W: Write>(&mut self, id: usize, out: &mut W) -> io::Result<()> {
        out.write_all(&self.nodes[id].name)?;
        out.write_all(b"\n")?;
        let arcs = std::mem::take(&mut self.nodes[id].arcs);
        for target in arcs {
            self.nodes[target].refcnt -= 1;
        }
        self.nodes[id].removed = true;
        Ok(())
    }

    fn clear_nodest(&mut self) {
        for node in &mut self.nodes {
            node.nodest = false;
        }
    }

    fn find_cycle(
        &mut self,
        from: usize,
        to: usize,
        longest: bool,
        cur_path: &mut Vec<usize>,
        best_path: &mut Vec<usize>,
    ) -> usize {
        if self.nodes[from].removed
            || self.nodes[from].nodest
            || self.nodes[from].mark
            || self.nodes[from].acyclic
        {
            return 0;
        }
        self.nodes[from].mark = true;
        let arcs = self.nodes[from].arcs.clone();
        let mut best_len = best_path.len();

        for next in arcs {
            cur_path.push(next);
            if next == to {
                if cur_path.len() > best_len {
                    best_len = cur_path.len();
                    best_path.clear();
                    best_path.extend_from_slice(cur_path);
                }
            } else if !(self.nodes[next].removed
                || self.nodes[next].mark
                || self.nodes[next].acyclic
                || self.nodes[next].nodest)
            {
                let len = self.find_cycle(next, to, longest, cur_path, best_path);
                if len == 0 {
                    self.nodes[next].nodest = true;
                }
                if len > best_len {
                    best_len = len;
                }
                if len > 0 && !longest {
                    cur_path.pop();
                    break;
                }
            }
            cur_path.pop();
        }

        self.nodes[from].mark = false;
        best_len
    }

    fn sort<W: Write, E: Write>(
        &mut self,
        out: &mut W,
        err: &mut E,
        opts: &Options,
    ) -> io::Result<()> {
        let mut remaining = self.nodes.len();
        let mut cur_path = Vec::new();
        let mut best_path = Vec::new();

        while remaining > 0 {
            loop {
                let mut progress = false;
                // Iterate in reverse insertion order to match FreeBSD's LIFO linked list head.
                for id in (0..self.nodes.len()).rev() {
                    if !self.nodes[id].removed && self.nodes[id].refcnt == 0 {
                        self.remove_node(id, out)?;
                        remaining -= 1;
                        progress = true;
                    }
                }
                if !progress || remaining == 0 {
                    break;
                }
            }

            if remaining == 0 {
                break;
            }

            let mut broke_cycle = false;
            for id in (0..self.nodes.len()).rev() {
                if !self.nodes[id].removed && !self.nodes[id].acyclic {
                    cur_path.clear();
                    best_path.clear();
                    let len = self.find_cycle(id, id, opts.longest, &mut cur_path, &mut best_path);
                    if len > 0 {
                        if !opts.quiet {
                            let _ = writeln!(err, "tsort: cycle in data");
                            for &cid in &best_path {
                                let _ = write!(err, "tsort: ");
                                let _ = err.write_all(&self.nodes[cid].name);
                                let _ = err.write_all(b"\n");
                            }
                        }
                        self.remove_node(id, out)?;
                        remaining -= 1;
                        self.clear_nodest();
                        broke_cycle = true;
                        break;
                    } else {
                        self.nodes[id].acyclic = true;
                        self.clear_nodest();
                    }
                }
            }

            if !broke_cycle {
                break;
            }
        }

        out.flush()
    }
}

pub fn tsort_bytes<W: Write, E: Write>(
    data: &[u8],
    out: &mut W,
    err: &mut E,
    quiet: bool,
) -> Result<(), &'static str> {
    let mut tokens: Vec<&[u8]> = Vec::new();
    let mut i = 0;
    while i < data.len() {
        while i < data.len() && is_ascii_space(data[i]) {
            i += 1;
        }
        if i >= data.len() {
            break;
        }
        let start = i;
        while i < data.len() && !is_ascii_space(data[i]) {
            i += 1;
        }
        tokens.push(&data[start..i]);
    }

    if tokens.len() % 2 != 0 {
        return Err("odd data count");
    }

    let mut graph = Graph::new();
    for pair in tokens.chunks_exact(2) {
        graph.add_arc(pair[0].to_vec(), pair[1].to_vec());
    }

    let opts = Options {
        quiet,
        ..Options::default()
    };
    graph.sort(out, err, &opts).map_err(|_| "stdout")
}

fn tokenize_data(data: &[u8], unicode: bool) -> Vec<Vec<u8>> {
    if unicode {
        if let Ok(s) = std::str::from_utf8(data) {
            return s
                .split_whitespace()
                .map(|tok| tok.as_bytes().to_vec())
                .collect();
        }
    }
    let mut tokens: Vec<Vec<u8>> = Vec::new();
    let mut i = 0;
    while i < data.len() {
        while i < data.len() && is_ascii_space(data[i]) {
            i += 1;
        }
        if i >= data.len() {
            break;
        }
        let start = i;
        while i < data.len() && !is_ascii_space(data[i]) {
            i += 1;
        }
        tokens.push(data[start..i].to_vec());
    }
    tokens
}

fn write_dot<W: Write>(graph: &Graph, out: &mut W) -> io::Result<()> {
    writeln!(out, "digraph tsort {{")?;
    for (id, node) in graph.nodes.iter().enumerate() {
        let from = String::from_utf8_lossy(&node.name);
        if node.arcs.is_empty() && node.refcnt == 0 {
            writeln!(out, "  {};", json_quote(&from))?;
        } else {
            for &to_id in &node.arcs {
                let to = String::from_utf8_lossy(&graph.nodes[to_id].name);
                writeln!(out, "  {} -> {};", json_quote(&from), json_quote(&to))?;
            }
        }
        let _ = id;
    }
    writeln!(out, "}}")?;
    out.flush()
}

fn mermaid_label(s: &str) -> String {
    s.replace('"', "#quot;")
}

fn write_mermaid<W: Write>(graph: &Graph, out: &mut W) -> io::Result<()> {
    writeln!(out, "flowchart TD")?;
    for (id, node) in graph.nodes.iter().enumerate() {
        let label = mermaid_label(&String::from_utf8_lossy(&node.name));
        writeln!(out, "  n{id}[\"{label}\"]")?;
    }
    for (id, node) in graph.nodes.iter().enumerate() {
        for &to_id in &node.arcs {
            writeln!(out, "  n{id} --> n{to_id}")?;
        }
    }
    out.flush()
}

fn sort_collect(graph: &mut Graph, longest: bool) -> (Vec<String>, Vec<Vec<String>>) {
    let mut order = Vec::with_capacity(graph.nodes.len());
    let mut cycles = Vec::new();
    let mut remaining = graph.nodes.len();
    let mut cur_path = Vec::new();
    let mut best_path = Vec::new();

    while remaining > 0 {
        loop {
            let mut progress = false;
            for id in (0..graph.nodes.len()).rev() {
                if !graph.nodes[id].removed && graph.nodes[id].refcnt == 0 {
                    order.push(String::from_utf8_lossy(&graph.nodes[id].name).into_owned());
                    let arcs = std::mem::take(&mut graph.nodes[id].arcs);
                    for target in arcs {
                        graph.nodes[target].refcnt -= 1;
                    }
                    graph.nodes[id].removed = true;
                    remaining -= 1;
                    progress = true;
                }
            }
            if !progress || remaining == 0 {
                break;
            }
        }

        if remaining == 0 {
            break;
        }

        let mut broke_cycle = false;
        for id in (0..graph.nodes.len()).rev() {
            if !graph.nodes[id].removed && !graph.nodes[id].acyclic {
                cur_path.clear();
                best_path.clear();
                let len = graph.find_cycle(id, id, longest, &mut cur_path, &mut best_path);
                if len > 0 {
                    let cyc: Vec<String> = best_path
                        .iter()
                        .map(|&cid| String::from_utf8_lossy(&graph.nodes[cid].name).into_owned())
                        .collect();
                    cycles.push(cyc);
                    order.push(String::from_utf8_lossy(&graph.nodes[id].name).into_owned());
                    let arcs = std::mem::take(&mut graph.nodes[id].arcs);
                    for target in arcs {
                        graph.nodes[target].refcnt -= 1;
                    }
                    graph.nodes[id].removed = true;
                    remaining -= 1;
                    graph.clear_nodest();
                    broke_cycle = true;
                    break;
                } else {
                    graph.nodes[id].acyclic = true;
                    graph.clear_nodest();
                }
            }
        }
        if !broke_cycle {
            break;
        }
    }

    (order, cycles)
}

fn write_json<W: Write>(graph: &mut Graph, longest: bool, out: &mut W) -> io::Result<()> {
    let (order, cycles) = sort_collect(graph, longest);
    write!(out, "{{\"order\":[")?;
    for (idx, name) in order.iter().enumerate() {
        if idx > 0 {
            write!(out, ",")?;
        }
        write!(out, "{}", json_quote(name))?;
    }
    write!(out, "],\"cycles\":[")?;
    for (ci, cyc) in cycles.iter().enumerate() {
        if ci > 0 {
            write!(out, ",")?;
        }
        write!(out, "[")?;
        for (ni, name) in cyc.iter().enumerate() {
            if ni > 0 {
                write!(out, ",")?;
            }
            write!(out, "{}", json_quote(name))?;
        }
        write!(out, "]")?;
    }
    writeln!(out, "]}}")?;
    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: tsort [-dlq] [file]");
            return ExitCode::FAILURE;
        }
    };

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    let mut data = Vec::new();
    let read_res = match opts.file {
        Some(ref p) => match File::open(Path::new(p)) {
            Ok(mut f) => f.read_to_end(&mut data),
            Err(e) => {
                eprintln!("tsort: {}: {e}", Path::new(p).display());
                return ExitCode::FAILURE;
            }
        },
        None => {
            if let Err(e) = robust_core::enter_sandbox() {
                eprintln!("tsort: capsicum: {e}");
                return ExitCode::FAILURE;
            }
            io::stdin().read_to_end(&mut data)
        }
    };

    if let Err(e) = read_res {
        eprintln!("tsort: {e}");
        return ExitCode::FAILURE;
    }

    let tokens = tokenize_data(&data, opts.unicode);
    if tokens.len() % 2 != 0 {
        eprintln!("tsort: odd data count");
        return ExitCode::FAILURE;
    }

    let mut graph = Graph::new();
    for pair in tokens.chunks_exact(2) {
        graph.add_arc(pair[0].clone(), pair[1].clone());
    }

    let stdout = io::stdout();
    let stderr = io::stderr();
    let mut out = BufWriter::new(stdout.lock());
    let mut err = stderr.lock();
    let res = match opts.format {
        OutputFormat::Plain => graph.sort(&mut out, &mut err, &opts),
        OutputFormat::Json => write_json(&mut graph, opts.longest, &mut out),
        OutputFormat::Dot => write_dot(&graph, &mut out),
        OutputFormat::Mermaid => write_mermaid(&graph, &mut out),
    };
    if let Err(e) = res {
        eprintln!("tsort: stdout: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_dag_and_detects_odd_count() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        tsort_bytes(b"a b\nb c\n", &mut out, &mut err, false).unwrap();
        assert_eq!(out, b"a\nb\nc\n");
        assert!(err.is_empty());

        assert_eq!(
            tsort_bytes(b"a b c\n", &mut out, &mut err, false),
            Err("odd data count")
        );
    }
}
