use std::process::Command;

fn eval_capture(src: &str) -> (String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_rosh"))
        .args(["-c", src, "rosh", "a", "b"])
        .output()
        .expect("failed to spawn rosh");
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    while s.ends_with('\n') {
        s.pop();
    }
    let code = out.status.code().unwrap_or(1);
    (s, code)
}

#[test]
fn vars_and_arithmetic() {
    let (out, rc) = eval_capture("x=6; y=7; echo $((x * y))");
    assert_eq!((out.as_str(), rc), ("42", 0));
}

#[test]
fn param_expansions() {
    let (out, rc) = eval_capture(
        r#"p=/usr/local/bin/rosh; echo "${p##*/}" "${p%/*}" "${#p}" "${unset_v:-fallback}""#,
    );
    assert_eq!((out.as_str(), rc), ("rosh /usr/local/bin 19 fallback", 0));
}

#[test]
fn control_flow_and_functions() {
    let prog = r#"
        add() {
            local s=$(($1 + $2))
            echo "$s"
        }
        sum=0
        for i in 1 2 3 4 5; do
            sum=$(add "$sum" "$i")
        done
        if [ "$sum" -eq 15 ]; then
            echo "OK:$sum"
        else
            echo "FAIL"
        fi
    "#;
    let (out, rc) = eval_capture(prog);
    assert_eq!((out.as_str(), rc), ("OK:15", 0));
}

#[test]
fn case_and_heredoc() {
    let prog = r#"
        case "hello.rs" in
            *.c) echo C ;;
            *.rs) echo RUST ;;
            *) echo OTHER ;;
        esac
    "#;
    let (out, rc) = eval_capture(prog);
    assert_eq!((out.as_str(), rc), ("RUST", 0));
}

#[test]
fn cmd_subst_case_getopts_setvar() {
    let prog = r#"
        res=$(
            case "foo" in
            bar|foo) echo MATCHED ;;
            esac
        )
        false
        x=1
        st=$?
        setvar myvar "hello"
        parse() {
            local OPTIND=1 opt out=""
            while getopts ab: opt; do
                out="${out}${opt}${OPTARG}"
            done
            shift $((OPTIND - 1))
            echo "$out:$1"
        }
        echo "$res:$st:$myvar:$(parse -a -b42 tail)"
    "#;
    let (out, rc) = eval_capture(prog);
    assert_eq!((out.as_str(), rc), ("MATCHED:0:hello:ab42:tail", 0));
}

#[test]
fn case_fallthrough_set_o_and_char_class() {
    let prog = r#"
        out=""
        case "inet6 fe80::1" in
        inet6[[:space:]]*)
            out="v6"
            ;&
        *)
            out="${out}+tunnel"
            ;;
        esac
        set -o noglob
        g="$-"
        set +o noglob
        echo "$out:$g"
    "#;
    let (out, rc) = eval_capture(prog);
    assert_eq!(rc, 0);
    assert!(out.starts_with("v6+tunnel:") && out.contains('f'), "got {out}");
}

#[test]
fn ansi_c_quoting_ifs_and_local_dash() {
    let prog = r#"
        f() {
            local -
            local IFS=$'\n'
            set -o noglob
            for x in $(printf 'a\nb\n'); do
                if [ "$x" = "a" ]; then
                    continue
                fi
                echo "GOT:$x:$-"
            done
        }
        f
        echo "AFTER:$-"
    "#;
    let (out, rc) = eval_capture(prog);
    assert_eq!(rc, 0);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "got {out:?}");
    assert!(lines[0].starts_with("GOT:b:") && lines[0].contains('f'), "{lines:?}");
    assert!(!lines[1].contains('f'), "local - should restore noglob: {lines:?}");
}

#[test]
fn alias_expansion_self_ref_and_quoting() {
    let prog = r#"
        alias greet='echo HELLO'
        alias echo='echo PREFIX'
        alias run='echo '
        alias hi='WORLD'
        alias piped='echo a b | tr a-z A-Z'
        greet
        echo test
        \echo raw1
        'echo' raw2
        run hi
        piped
        unalias echo
        echo plain
    "#;
    let (out, rc) = eval_capture(prog);
    assert_eq!(rc, 0);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        vec![
            "PREFIX HELLO",
            "PREFIX test",
            "raw1",
            "raw2",
            "PREFIX WORLD",
            "PREFIX A B",
            "plain",
        ]
    );
}

#[test]
fn zsh_equals_expansion() {
    let prog = r#"
        echo =sh
        echo \=sh '=sh' "=sh" = ==
        p==sh
        echo "$p"
    "#;
    let (out, rc) = eval_capture(prog);
    assert_eq!(rc, 0);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "got {lines:?}");
    assert!(lines[0].ends_with("/sh"), "expected path to sh, got {}", lines[0]);
    assert_eq!(lines[1], "=sh =sh =sh = ==");
    assert_eq!(lines[2], lines[0]);

    // Non-existent command returns error
    let (_, rc_err) = eval_capture("echo =definitely_no_such_cmd_rosh_999");
    assert_ne!(rc_err, 0);
}

#[test]
fn test_builtin_negation_and_compound_parens() {
    let prog = r#"
        [ ! -f /nonexistent_rosh_test_path_999 ] && echo NEG_FILE_OK
        [ -d / -a ! -f /nonexistent_rosh_test_path_999 ] && echo CLEANVAR_STYLE_OK
        [ ! "a" = "b" ] && echo NEG_EQ_OK
        [ \( "a" = "a" \) -o \( "b" = "c" \) ] && echo COMPOUND_PAREN_OK
    "#;
    let (out, rc) = eval_capture(prog);
    assert_eq!(rc, 0);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        vec![
            "NEG_FILE_OK",
            "CLEANVAR_STYLE_OK",
            "NEG_EQ_OK",
            "COMPOUND_PAREN_OK",
        ]
    );
}
