//! CLI parser for `bsddialog` / `dialog` options and widget specifications.

use std::ffi::OsString;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    Color,
    BlackWhite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputDest {
    Stderr,
    Stdout,
    Fd(i32),
}

#[derive(Debug, Clone)]
pub struct CommonOpts {
    pub title: Option<String>,
    pub backtitle: Option<String>,
    pub hline: Option<String>,
    pub ok_label: String,
    pub cancel_label: String,
    pub yes_label: String,
    pub no_label: String,
    pub exit_label: String,
    pub default_no: bool,
    pub default_item: Option<String>,
    pub disable_esc: bool,
    pub no_cancel: bool,
    pub no_ok: bool,
    pub no_shadow: bool,
    pub ascii_lines: bool,
    pub no_lines: bool,
    pub insecure: bool,
    pub clear_screen: bool,
    pub alternate_screen: bool,
    pub separate_output: bool,
    pub quoted: bool,
    pub single_quoted: bool,
    pub output_separator: String,
    pub output_dest: OutputDest,
    pub sleep_secs: u64,
    pub theme: Theme,
    pub ok_exit_code: u8,
    pub cancel_exit_code: u8,
    pub esc_exit_code: u8,
    pub error_exit_code: u8,
}

impl Default for CommonOpts {
    fn default() -> Self {
        Self {
            title: None,
            backtitle: None,
            hline: None,
            ok_label: "OK".to_string(),
            cancel_label: "Cancel".to_string(),
            yes_label: "Yes".to_string(),
            no_label: "No".to_string(),
            exit_label: "EXIT".to_string(),
            default_no: false,
            default_item: None,
            disable_esc: false,
            no_cancel: false,
            no_ok: false,
            no_shadow: false,
            ascii_lines: false,
            no_lines: false,
            insecure: false,
            clear_screen: false,
            alternate_screen: true,
            separate_output: false,
            quoted: false,
            single_quoted: false,
            output_separator: " ".to_string(),
            output_dest: OutputDest::Stderr,
            sleep_secs: 0,
            theme: Theme::Color,
            ok_exit_code: 0,
            cancel_exit_code: 1,
            esc_exit_code: 5,
            error_exit_code: 255,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    pub tag: String,
    pub desc: String,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogKind {
    MsgBox,
    YesNo,
    InfoBox,
    InputBox { init: String },
    PasswordBox { init: String },
    Menu { menu_rows: i32, items: Vec<ListItem> },
    RadioList { menu_rows: i32, items: Vec<ListItem> },
    CheckList { menu_rows: i32, items: Vec<ListItem> },
    Gauge { percent: u8 },
    TextBox,
    Pause { seconds: u64 },
}

#[derive(Debug, Clone)]
pub struct DialogSpec {
    pub opts: CommonOpts,
    pub kind: DialogKind,
    pub text: String,
    pub rows: i32,
    pub cols: i32,
}

#[derive(Debug, Clone)]
pub enum ParseResult {
    Help,
    Version,
    PrintMaxSize,
    Dialogs(Vec<DialogSpec>),
}

fn next_str(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    if *i >= args.len() {
        return Err(format!("option {flag} requires an argument"));
    }
    let s = args[*i].clone();
    *i += 1;
    Ok(s)
}

fn next_i32(args: &[String], i: &mut usize, flag: &str) -> Result<i32, String> {
    let s = next_str(args, i, flag)?;
    s.parse::<i32>()
        .map_err(|_| format!("invalid integer for {flag}: {s}"))
}

fn next_u8(args: &[String], i: &mut usize, flag: &str) -> Result<u8, String> {
    let s = next_str(args, i, flag)?;
    s.parse::<u8>()
        .map_err(|_| format!("invalid exit code for {flag}: {s}"))
}

fn is_on(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "on" | "1" | "true" | "yes"
    )
}

/// Parse `bsddialog` / `dialog` CLI arguments into one or more chained `DialogSpec`s.
pub fn parse_args(raw: &[OsString]) -> Result<ParseResult, String> {
    let args: Vec<String> = raw
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    if args.is_empty() {
        return Err("missing dialog option (try --help)".to_string());
    }

    let mut dialogs = Vec::new();
    let mut opts = CommonOpts::default();
    let mut current_dialog: Option<(DialogKind, String, i32, i32)> = None;
    let mut i = 0;

    while i < args.len() {
        let arg = args[i].as_str();
        i += 1;

        match arg {
            "--help" | "-h" => return Ok(ParseResult::Help),
            "--version" | "--print-version" => return Ok(ParseResult::Version),
            "--print-maxsize" => return Ok(ParseResult::PrintMaxSize),
            "--and-dialog" | "--and-widget" => {
                let (kind, text, rows, cols) = current_dialog
                    .take()
                    .ok_or_else(|| format!("{arg} without preceding dialog"))?;
                dialogs.push(DialogSpec {
                    opts: opts.clone(),
                    kind,
                    text,
                    rows,
                    cols,
                });
                opts = CommonOpts::default();
            }
            // Common options
            "--title" => opts.title = Some(next_str(&args, &mut i, arg)?),
            "--backtitle" => opts.backtitle = Some(next_str(&args, &mut i, arg)?),
            "--hline" => opts.hline = Some(next_str(&args, &mut i, arg)?),
            "--ok-label" => opts.ok_label = next_str(&args, &mut i, arg)?,
            "--cancel-label" => opts.cancel_label = next_str(&args, &mut i, arg)?,
            "--yes-label" => opts.yes_label = next_str(&args, &mut i, arg)?,
            "--no-label" => opts.no_label = next_str(&args, &mut i, arg)?,
            "--exit-label" => opts.exit_label = next_str(&args, &mut i, arg)?,
            "--default-no" | "--defaultno" => opts.default_no = true,
            "--default-item" => opts.default_item = Some(next_str(&args, &mut i, arg)?),
            "--disable-esc" => opts.disable_esc = true,
            "--no-cancel" | "--nocancel" => opts.no_cancel = true,
            "--no-ok" | "--nook" => opts.no_ok = true,
            "--no-shadow" => opts.no_shadow = true,
            "--shadow" => opts.no_shadow = false,
            "--ascii-lines" => opts.ascii_lines = true,
            "--no-lines" => opts.no_lines = true,
            "--insecure" => opts.insecure = true,
            "--clear" | "--clear-screen" | "--clear-dialog" => opts.clear_screen = true,
            "--alternate-screen" => opts.alternate_screen = true,
            "--normal-screen" => opts.alternate_screen = false,
            "--separate-output" => opts.separate_output = true,
            "--quoted" => opts.quoted = true,
            "--single-quoted" => opts.single_quoted = true,
            "--output-separator" | "--separator" => {
                opts.output_separator = next_str(&args, &mut i, arg)?;
            }
            "--stdout" => opts.output_dest = OutputDest::Stdout,
            "--stderr" => opts.output_dest = OutputDest::Stderr,
            "--output-fd" => {
                let fd = next_i32(&args, &mut i, arg)?;
                opts.output_dest = OutputDest::Fd(fd);
            }
            "--sleep" => {
                let secs = next_i32(&args, &mut i, arg)?;
                opts.sleep_secs = secs.max(0) as u64;
            }
            "--theme" => {
                let t = next_str(&args, &mut i, arg)?;
                opts.theme = match t.as_str() {
                    "blackwhite" | "bw" => Theme::BlackWhite,
                    "3d" | "flat" | "default" | "bsddialog" => Theme::Color,
                    _ => return Err(format!("unknown theme: {t}")),
                };
            }
            "--ok-exit-code" => opts.ok_exit_code = next_u8(&args, &mut i, arg)?,
            "--cancel-exit-code" => opts.cancel_exit_code = next_u8(&args, &mut i, arg)?,
            "--esc-exit-code" => opts.esc_exit_code = next_u8(&args, &mut i, arg)?,
            "--error-exit-code" => opts.error_exit_code = next_u8(&args, &mut i, arg)?,
            // Ignored compatibility flags (accepted silently)
            "--colors" | "--cr-wrap" | "--text-escape" | "--tab-escape" | "--no-collapse"
            | "--trim" | "--ignore" | "--switch-buttons" | "--item-bottom-desc" => {}
            "--tab-len" | "--begin-x" | "--begin-y" | "--max-input" | "--columns-per-row" => {
                let _ = next_str(&args, &mut i, arg)?;
            }
            // Dialogs
            "--msgbox" => {
                let text = next_str(&args, &mut i, arg)?;
                let rows = next_i32(&args, &mut i, arg)?;
                let cols = next_i32(&args, &mut i, arg)?;
                current_dialog = Some((DialogKind::MsgBox, text, rows, cols));
            }
            "--yesno" => {
                let text = next_str(&args, &mut i, arg)?;
                let rows = next_i32(&args, &mut i, arg)?;
                let cols = next_i32(&args, &mut i, arg)?;
                current_dialog = Some((DialogKind::YesNo, text, rows, cols));
            }
            "--infobox" => {
                let text = next_str(&args, &mut i, arg)?;
                let rows = next_i32(&args, &mut i, arg)?;
                let cols = next_i32(&args, &mut i, arg)?;
                current_dialog = Some((DialogKind::InfoBox, text, rows, cols));
            }
            "--textbox" => {
                let path = next_str(&args, &mut i, arg)?;
                let rows = next_i32(&args, &mut i, arg)?;
                let cols = next_i32(&args, &mut i, arg)?;
                current_dialog = Some((DialogKind::TextBox, path, rows, cols));
            }
            "--inputbox" | "--passwordbox" => {
                let text = next_str(&args, &mut i, arg)?;
                let rows = next_i32(&args, &mut i, arg)?;
                let cols = next_i32(&args, &mut i, arg)?;
                let init = if i < args.len() && !args[i].starts_with("--") {
                    let s = args[i].clone();
                    i += 1;
                    s
                } else {
                    String::new()
                };
                let kind = if arg == "--inputbox" {
                    DialogKind::InputBox { init }
                } else {
                    DialogKind::PasswordBox { init }
                };
                current_dialog = Some((kind, text, rows, cols));
            }
            "--gauge" => {
                let text = next_str(&args, &mut i, arg)?;
                let rows = next_i32(&args, &mut i, arg)?;
                let cols = next_i32(&args, &mut i, arg)?;
                let percent = if i < args.len() && !args[i].starts_with("--") {
                    let p = args[i]
                        .parse::<i32>()
                        .map_err(|_| format!("invalid percent for --gauge: {}", args[i]))?;
                    i += 1;
                    p.clamp(0, 100) as u8
                } else {
                    0
                };
                current_dialog = Some((DialogKind::Gauge { percent }, text, rows, cols));
            }
            "--pause" => {
                let text = next_str(&args, &mut i, arg)?;
                let rows = next_i32(&args, &mut i, arg)?;
                let cols = next_i32(&args, &mut i, arg)?;
                let secs = next_i32(&args, &mut i, arg)?;
                current_dialog = Some((
                    DialogKind::Pause {
                        seconds: secs.max(0) as u64,
                    },
                    text,
                    rows,
                    cols,
                ));
            }
            "--menu" => {
                let text = next_str(&args, &mut i, arg)?;
                let rows = next_i32(&args, &mut i, arg)?;
                let cols = next_i32(&args, &mut i, arg)?;
                let menu_rows = next_i32(&args, &mut i, arg)?;
                let mut items = Vec::new();
                while i + 1 < args.len() && !args[i].starts_with("--") {
                    let tag = args[i].clone();
                    let desc = args[i + 1].clone();
                    i += 2;
                    items.push(ListItem {
                        tag,
                        desc,
                        selected: false,
                    });
                }
                if items.is_empty() {
                    return Err("--menu requires at least one <tag> <desc> pair".to_string());
                }
                current_dialog = Some((DialogKind::Menu { menu_rows, items }, text, rows, cols));
            }
            "--radiolist" | "--checklist" => {
                let text = next_str(&args, &mut i, arg)?;
                let rows = next_i32(&args, &mut i, arg)?;
                let cols = next_i32(&args, &mut i, arg)?;
                let menu_rows = next_i32(&args, &mut i, arg)?;
                let mut items = Vec::new();
                while i + 2 < args.len() && !args[i].starts_with("--") {
                    let tag = args[i].clone();
                    let desc = args[i + 1].clone();
                    let selected = is_on(&args[i + 2]);
                    i += 3;
                    items.push(ListItem {
                        tag,
                        desc,
                        selected,
                    });
                }
                if items.is_empty() {
                    return Err(format!("{arg} requires at least one <tag> <desc> <on|off> tuple"));
                }
                if arg == "--radiolist" {
                    // Ensure at most one radio item is initially selected
                    let mut seen = false;
                    for item in &mut items {
                        if item.selected {
                            if seen {
                                item.selected = false;
                            } else {
                                seen = true;
                            }
                        }
                    }
                    current_dialog =
                        Some((DialogKind::RadioList { menu_rows, items }, text, rows, cols));
                } else {
                    current_dialog =
                        Some((DialogKind::CheckList { menu_rows, items }, text, rows, cols));
                }
            }
            other => {
                return Err(format!("unknown option: {other}"));
            }
        }
    }

    if let Some((kind, text, rows, cols)) = current_dialog {
        dialogs.push(DialogSpec {
            opts,
            kind,
            text,
            rows,
            cols,
        });
    }

    if dialogs.is_empty() {
        return Err("no dialog specified (try --help)".to_string());
    }

    Ok(ParseResult::Dialogs(dialogs))
}
