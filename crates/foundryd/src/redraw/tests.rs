use super::*;

const SIZE: TerminalSize = TerminalSize { cols: 20, rows: 6 };

#[derive(Debug, PartialEq)]
struct Shown {
    rows: Vec<Vec<String>>,
    cursor: (i32, usize),
    mode: TermMode,
}

fn shown(bytes: &[u8]) -> Shown {
    let mut term = Term::new(config(), &Screen(SIZE), VoidListener);
    Processor::<NeverHeld>::new().advance(&mut term, bytes);
    let mut rows = lines(&term);
    if term.mode().contains(TermMode::ALT_SCREEN) {
        let cursor = term.grid().cursor.point;
        let mode = *term.mode();
        term.swap_alt();
        rows.extend(lines(&term));
        return Shown {
            rows,
            cursor: (cursor.line.0, cursor.column.0),
            mode,
        };
    }
    let cursor = term.grid().cursor.point;
    Shown {
        rows,
        cursor: (cursor.line.0, cursor.column.0),
        mode: *term.mode(),
    }
}

fn lines(term: &Term<VoidListener>) -> Vec<Vec<String>> {
    let grid = term.grid();
    (grid.topmost_line().0..=grid.bottommost_line().0)
        .map(|line| {
            let row = &grid[Line(line)];
            (0..grid.columns())
                .map(|column| &row[Column(column)])
                .map(|cell| {
                    if blank(cell) {
                        return String::new();
                    }
                    format!(
                        "{}{:?} {:?} {:?} {:?} {:?} {:?}",
                        cell.c,
                        cell.zerowidth(),
                        cell.fg,
                        cell.bg,
                        cell.flags - Flags::WRAPLINE,
                        cell.underline_color(),
                        cell.hyperlink().map(|link| link.uri().to_owned()),
                    )
                })
                .collect()
        })
        .collect()
}

fn same_then(bytes: &[u8], next: &[u8]) {
    let redrawn = [&redraw(bytes, SIZE)[..], next].concat();
    let whole = [bytes, next].concat();
    assert_eq!(
        shown(&redrawn),
        shown(&whole),
        "{:?} redrawn as {:?}",
        String::from_utf8_lossy(&whole),
        String::from_utf8_lossy(&redrawn)
    );
}

#[test]
fn megabytes_of_a_session_redrawing_its_screen_become_one_screen() {
    let mut bytes = b"\x1b[?1049h\x1b[2J\x1b[H\x1b[?1002h\x1b[?1006h".to_vec();
    for frame in 0..100_000 {
        bytes.extend(
            format!(
                "\x1b[?25l\x1b[{};1H\x1b[38;2;215;119;87mframe {frame}\x1b[39m\x1b[K\x1b[?25h",
                frame % 6 + 1
            )
            .into_bytes(),
        );
    }
    assert!(bytes.len() > 4_000_000);

    assert!(redraw(&bytes, SIZE).len() < 1_000);
    same_then(&bytes, b"typed");
}

#[test]
fn text_keeps_its_colours_styles_and_links() {
    for styled in [
        "\x1b[31mred\x1b[92mbright\x1b[0mplain",
        "\x1b[38;5;200;48;5;17mindexed\x1b[0m",
        "\x1b[38;2;1;2;3;48;2;4;5;6mrgb\x1b[0m x",
        "\x1b[1mbold\x1b[2mdim\x1b[3mitalic",
        "\x1b[7minverse\x1b[8mhidden\x1b[9mstruck",
        "\x1b[4ma\x1b[4:2mb\x1b[4:3mc\x1b[4:4md\x1b[4:5me\x1b[58;2;9;8;7mf\x1b[0mg",
        "\x1b]8;;https://example.com/1\x1b\\#1\x1b]8;;\x1b\\ plain",
        "\x1b[41m   \x1b[0m\r\n\x1b[44m\x1b[K",
    ] {
        same_then(styled.as_bytes(), b" on");
    }
}

#[test]
fn wide_and_combining_characters_keep_their_columns() {
    same_then("日本語 ✅ e\u{301}! 🚀 end".as_bytes(), b" on");
    same_then("1234567890123456789日x".as_bytes(), b" on");
    same_then("123456789012345678日x".as_bytes(), b" on");
}

#[test]
fn the_scrollback_is_kept_with_its_wrapped_lines_still_one_line() {
    let long = "a line longer than the twenty columns it is shown in";
    let lines: String = (0..40).map(|n| format!("{n} {long}\r\n")).collect();
    same_then(lines.as_bytes(), b"next\r\n");

    let redrawn = String::from_utf8(redraw(lines.as_bytes(), SIZE)).unwrap();
    assert!(redrawn.contains(&format!("38 {long}\r\n39 {long}")));
}

#[test]
fn a_blank_row_a_line_wrapped_onto_is_still_a_row() {
    same_then(b"12345678901234567890 \x1b[2K\r\nafter", b" on");
}

#[test]
fn the_shell_under_a_full_screen_program_comes_back_when_it_exits() {
    let shell: String = (0..12).map(|n| format!("line {n}\r\n")).collect();
    let bytes = format!("{shell}$ vim\x1b[?1049h\x1b[H\x1b[2Jfull screen");
    same_then(bytes.as_bytes(), b" more");
    same_then(bytes.as_bytes(), b"\x1b[?1049l\r\n$ back");
}

#[test]
fn what_the_program_set_still_holds_for_what_it_writes_next() {
    let next = b"x\r\n\n\n\n\n\nlast\x1b8restored\x1b[5;1Hthere";
    for set in [
        "\x1b[2;4r\x1b[4;1Hregion",
        "\x1b[2;4r\x1b[?6h\x1b[2;3Horigin",
        "\x1b[3;7H\x1b[32m\x1b7\x1b[0m\x1b[1;1Hsaved",
        "12345678901234567890",
        "123456789012345678日",
        "\x1b[35mpen",
        "\x1b(0lqk",
        "\x1b)0\x0elqk",
        "\x1b)0\x0elqk\x0f",
        "\x1b*0\x1b+0",
        "\x1b[?7lno wrap",
        "insert\x1b[4h\x1b[1;1H",
        "\x1b[?1h\x1b=\x1b[?1000h\x1b[?1006h",
        "\x1b[?1003h\x1b[?1004h\x1b[?2004h",
        "\x1b[?25l",
        "\x1b[20h",
    ] {
        same_then(set.as_bytes(), next);
        same_then(format!("under\x1b[?1049h{set}").as_bytes(), next);
    }
}

#[test]
fn the_palette_and_the_cursor_a_program_chose_are_sent_again() {
    let redrawn = redraw(
        b"\x1b]4;1;rgb:12/34/56\x07\x1b]11;#010203\x07\x1b[5 q",
        SIZE,
    );
    let redrawn = String::from_utf8(redrawn).unwrap();
    assert!(
        redrawn.contains("\x1b]4;1;rgb:12/34/56\x1b\\"),
        "{redrawn:?}"
    );
    assert!(
        redrawn.contains("\x1b]11;rgb:01/02/03\x1b\\"),
        "{redrawn:?}"
    );
    assert!(redrawn.contains("\x1b[5 q"), "{redrawn:?}");
    assert!(
        !String::from_utf8(redraw(b"x", SIZE))
            .unwrap()
            .contains(" q")
    );
}

#[test]
fn a_question_the_program_asked_the_terminal_is_not_asked_again() {
    let redrawn = redraw(b"\x1b[c\x1b[>0q\x1b[6n\x1b]11;?\x07shown", SIZE);
    assert!(redrawn.windows(5).any(|shown| shown == b"shown"));
    assert_eq!(redrawn, redraw(b"shown", SIZE));
}

#[test]
fn bytes_cut_anywhere_go_on_as_if_they_had_not_been() {
    let bytes = "a\x1b[1;38;2;1;2;3mb\x1b]8;;https://e.com\x1b\\日\x1b]8;;\x1b\\\x1b]0;é title\x07\
                 \x1bP+q\x1b\\\x1b(0q\x1b(B🚀\x1b[?1049h\x1b[2;2Hc\x1b7\x1b[?2026hd\x1b[?2026l\x1b8e"
        .as_bytes();
    for at in 0..=bytes.len() {
        same_then(&bytes[..at], &bytes[at..]);
    }
}

#[test]
fn a_size_no_viewer_has_is_not_drawn_to() {
    for (cols, rows) in [(0, 0), (1, 24), (80, 0), (501, 24), (80, 301)] {
        assert!(!drawable(TerminalSize { cols, rows }), "{cols}x{rows}");
    }
    assert!(drawable(TerminalSize { cols: 80, rows: 24 }));
    assert!(drawable(TerminalSize {
        cols: 500,
        rows: 300
    }));
}

#[test]
fn a_line_drawing_set_shifted_in_later_still_draws_lines() {
    same_then(b"\x1b)0plain", b"\x0elqk\x0fplain");
}

#[tokio::test]
async fn bytes_the_redraw_would_make_longer_are_sent_as_they_were() {
    let bytes = Bytes::from_static(b"ab");
    assert!(redraw(&bytes, SIZE).len() > bytes.len());
    assert_eq!(redrawn(bytes.clone(), Some(SIZE)).await, bytes);
}

#[tokio::test]
async fn a_viewer_with_no_size_or_one_no_viewer_has_gets_the_bytes_as_they_were() {
    let bytes = Bytes::from_static(b"kept bytes");
    for size in [None, Some(TerminalSize { cols: 1, rows: 24 })] {
        let sent = redrawn_by(bytes.clone(), size, |_, _| Vec::new()).await;
        assert_eq!(sent, bytes, "{size:?}");
    }
}

#[tokio::test]
async fn a_redraw_that_panics_sends_the_bytes_as_they_were() {
    let bytes = Bytes::from_static(b"kept bytes");
    let sent = redrawn_by(bytes.clone(), Some(SIZE), |_, _| panic!("no screen")).await;
    assert_eq!(sent, bytes);
}

#[tokio::test]
async fn one_screen_is_redrawn_at_a_time_even_after_its_viewer_left() {
    let (started, on_start) = std::sync::mpsc::channel();
    let (go, on_go) = std::sync::mpsc::channel::<()>();
    let first = tokio::spawn(redrawn_by(
        Bytes::from_static(b"first"),
        Some(SIZE),
        move |_, _| {
            started.send(()).unwrap();
            on_go.recv().unwrap();
            Vec::new()
        },
    ));
    tokio::task::spawn_blocking(move || on_start.recv().unwrap())
        .await
        .unwrap();
    first.abort();

    let mut second = std::pin::pin!(redrawn_by(
        Bytes::from_static(b"second"),
        Some(SIZE),
        |_, _| b"2".to_vec(),
    ));
    let waited = tokio::time::timeout(Duration::from_millis(200), second.as_mut()).await;
    assert!(waited.is_err(), "the second redraw ran beside the first");
    go.send(()).unwrap();
    assert_eq!(second.await, Bytes::from_static(b"2"));
}

mod redraw_cache {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test]
    async fn concurrent_and_repeated_redraws_with_same_input_deduplicate_work() {
        let cache = Arc::new(RedrawCache::new(4, CACHE_BYTES));
        let calls = Arc::new(AtomicUsize::new(0));
        let (started, on_start) = std::sync::mpsc::channel();
        let (go, on_go) = std::sync::mpsc::channel::<()>();
        let go_rx = Arc::new(std::sync::Mutex::new(Some(on_go)));
        let input = Bytes::from_static(b"long terminal snapshot payload that shrinks on redraw");

        let mut tasks = Vec::new();
        for i in 0..6 {
            let cache = cache.clone();
            let calls = calls.clone();
            let started = started.clone();
            let go_rx = go_rx.clone();
            let input = input.clone();
            tasks.push(tokio::spawn(async move {
                let first_tx = started;
                cache
                    .redrawn_by(input, Some(SIZE), move |_, _| {
                        let n = calls.fetch_add(1, Ordering::SeqCst);
                        if n == 0 {
                            let _ = first_tx.send(i);
                            if let Some(rx) = go_rx.lock().unwrap().take() {
                                let _ = rx.recv();
                            }
                        }
                        b"short".to_vec()
                    })
                    .await
            }));
        }

        tokio::task::spawn_blocking(move || on_start.recv().unwrap())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        go.send(()).unwrap();

        for task in tasks {
            assert_eq!(task.await.unwrap(), Bytes::from_static(b"short"));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let cached = cache
            .redrawn_by(input.clone(), Some(SIZE), {
                let calls = calls.clone();
                move |_, _| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    b"other".to_vec()
                }
            })
            .await;
        assert_eq!(cached, Bytes::from_static(b"short"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let other_size = TerminalSize { cols: 40, rows: 10 };
        let missed = cache
            .redrawn_by(input, Some(other_size), {
                let calls = calls.clone();
                move |_, _| {
                    calls.fetch_add(1, Ordering::SeqCst);
                    b"sized".to_vec()
                }
            })
            .await;
        assert_eq!(missed, Bytes::from_static(b"sized"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn aborted_leader_still_delivers_singleflight_result_to_followers() {
        let cache = Arc::new(RedrawCache::new(4, CACHE_BYTES));
        let calls = Arc::new(AtomicUsize::new(0));
        let (started, on_start) = std::sync::mpsc::channel();
        let (go, on_go) = std::sync::mpsc::channel::<()>();
        let input = Bytes::from_static(b"another long terminal snapshot payload to shrink");

        let leader = {
            let cache = cache.clone();
            let calls = calls.clone();
            let input = input.clone();
            tokio::spawn(async move {
                cache
                    .redrawn_by(input, Some(SIZE), move |_, _| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        started.send(()).unwrap();
                        on_go.recv().unwrap();
                        b"done".to_vec()
                    })
                    .await
            })
        };

        tokio::task::spawn_blocking(move || on_start.recv().unwrap())
            .await
            .unwrap();

        let follower = {
            let cache = cache.clone();
            let calls = calls.clone();
            let input = input.clone();
            tokio::spawn(async move {
                cache
                    .redrawn_by(input, Some(SIZE), move |_, _| {
                        calls.fetch_add(1, Ordering::SeqCst);
                        b"dup".to_vec()
                    })
                    .await
            })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        leader.abort();
        go.send(()).unwrap();

        assert_eq!(follower.await.unwrap(), Bytes::from_static(b"done"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cache_evicts_oldest_entries_beyond_capacity() {
        let cache = RedrawCache::new(2, CACHE_BYTES);
        for b in [
            Bytes::from_static(b"payload-aaaaaaaaaaaaaaaaa"),
            Bytes::from_static(b"payload-bbbbbbbbbbbbbbbbb"),
            Bytes::from_static(b"payload-ccccccccccccccccc"),
        ] {
            let got = cache.redrawn_by(b, Some(SIZE), |_, _| b"ok".to_vec()).await;
            assert_eq!(got, Bytes::from_static(b"ok"));
        }
        assert_eq!(cache.len(), 2);
    }

    #[tokio::test]
    async fn cache_keeps_no_more_redrawn_bytes_than_its_budget() {
        let cache = RedrawCache::new(8, 10);
        for (input, drawn) in [
            (&b"payload-aaaaaaaaaaaaaaaaa"[..], &b"aaaaaa"[..]),
            (&b"payload-bbbbbbbbbbbbbbbbb"[..], &b"bbbbbb"[..]),
            (&b"payload-ccccccccccccccccc"[..], &b"ccccccccccccc"[..]),
        ] {
            let got = cache
                .redrawn_by(Bytes::from_static(input), Some(SIZE), move |_, _| {
                    drawn.to_vec()
                })
                .await;
            assert_eq!(got, Bytes::from_static(drawn));
        }
        assert_eq!(cache.len(), 1);
        let held = cache.state.lock().unwrap().held;
        assert_eq!(held, 6);
    }

    fn counted(
        calls: &Arc<AtomicUsize>,
        out: &'static [u8],
    ) -> impl FnOnce(&[u8], TerminalSize) -> Vec<u8> + Send + 'static {
        let calls = calls.clone();
        move |_, _| {
            calls.fetch_add(1, Ordering::SeqCst);
            out.to_vec()
        }
    }

    #[tokio::test]
    async fn a_redraw_no_smaller_is_kept_and_sends_the_bytes_again_without_drawing() {
        let cache = RedrawCache::new(4, CACHE_BYTES);
        let calls = Arc::new(AtomicUsize::new(0));
        let input = Bytes::from_static(b"short");
        for _ in 0..2 {
            let got = cache
                .redrawn_by(
                    input.clone(),
                    Some(SIZE),
                    counted(&calls, b"much longer than the input"),
                )
                .await;
            assert_eq!(got, input);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_redraw_that_panicked_is_not_kept_and_the_next_attach_draws() {
        let cache = RedrawCache::new(4, CACHE_BYTES);
        let input = Bytes::from_static(b"a snapshot long enough to shrink");
        let failed = cache
            .redrawn_by(input.clone(), Some(SIZE), |_, _| panic!("no screen"))
            .await;
        assert_eq!(failed, input);
        let calls = Arc::new(AtomicUsize::new(0));
        let drawn = cache
            .redrawn_by(input, Some(SIZE), counted(&calls, b"drawn"))
            .await;
        assert_eq!(drawn, Bytes::from_static(b"drawn"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_screen_read_again_is_kept_over_an_older_one() {
        let cache = RedrawCache::new(2, CACHE_BYTES);
        let calls = Arc::new(AtomicUsize::new(0));
        let a = Bytes::from_static(b"payload-aaaaaaaaaaaaaaaaa");
        let b = Bytes::from_static(b"payload-bbbbbbbbbbbbbbbbb");
        let c = Bytes::from_static(b"payload-ccccccccccccccccc");
        cache
            .redrawn_by(a.clone(), Some(SIZE), counted(&calls, b"a"))
            .await;
        cache
            .redrawn_by(b.clone(), Some(SIZE), counted(&calls, b"b"))
            .await;
        cache
            .redrawn_by(a.clone(), Some(SIZE), counted(&calls, b"a"))
            .await;
        cache.redrawn_by(c, Some(SIZE), counted(&calls, b"c")).await;
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        cache.redrawn_by(a, Some(SIZE), counted(&calls, b"a")).await;
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        cache.redrawn_by(b, Some(SIZE), counted(&calls, b"b")).await;
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn a_viewer_that_leaves_while_queued_draws_nothing_and_the_one_waiting_draws_instead() {
        let cache = Arc::new(RedrawCache::new(4, CACHE_BYTES));
        let (started, on_start) = std::sync::mpsc::channel();
        let (go, on_go) = std::sync::mpsc::channel::<()>();
        let busy = tokio::spawn(redrawn_by(
            Bytes::from_static(b"busy"),
            Some(SIZE),
            move |_, _| {
                started.send(()).unwrap();
                on_go.recv().unwrap();
                Vec::new()
            },
        ));
        tokio::task::spawn_blocking(move || on_start.recv().unwrap())
            .await
            .unwrap();

        let input = Bytes::from_static(b"a snapshot two viewers want redrawn");
        let left = Arc::new(AtomicUsize::new(0));
        let leader = tokio::spawn({
            let cache = cache.clone();
            let input = input.clone();
            let draw = counted(&left, b"left");
            async move { cache.redrawn_by(input, Some(SIZE), draw).await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        let stayed = Arc::new(AtomicUsize::new(0));
        let follower = tokio::spawn({
            let cache = cache.clone();
            let input = input.clone();
            let draw = counted(&stayed, b"stayed");
            async move { cache.redrawn_by(input, Some(SIZE), draw).await }
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        leader.abort();
        go.send(()).unwrap();
        busy.await.unwrap();

        assert_eq!(follower.await.unwrap(), Bytes::from_static(b"stayed"));
        assert_eq!(left.load(Ordering::SeqCst), 0);
        assert_eq!(stayed.load(Ordering::SeqCst), 1);
    }
}
