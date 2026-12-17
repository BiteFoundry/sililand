//! Terminal environment classification, `SILILAND_SURFACE` precedence and
//! the colour downgrade, all from injected variables: nothing here reads
//! the host's environment or touches its terminal.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use sililand::render::{
    SurfaceArg, SurfaceKind, TerminalCaps, TerminalEnv, resolve_surface, resolve_surface_arg,
};
use sililand::tui::{downgrade_buffer_colors, resolve_pnr_surface_with_env, rgb_to_ansi256};

fn env_on(is_windows: bool, vars: &[(&str, &str)]) -> TerminalEnv {
    TerminalEnv::from_env_with(is_windows, |key| {
        vars.iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.to_string())
    })
}

fn unix(vars: &[(&str, &str)]) -> TerminalEnv {
    env_on(false, vars)
}

/// The caps for `arg` on a terminal, and how many times it was probed; the
/// probe answers Kitty and Sixel.
fn probe(arg: SurfaceArg, env: &TerminalEnv) -> (TerminalCaps, usize) {
    let mut probes = 0;
    let caps = TerminalCaps::for_surface_when_env(arg, true, env, || {
        probes += 1;
        TerminalCaps {
            kitty: true,
            sixel: true,
            ..TerminalCaps::default_for_env(env)
        }
    });
    (caps, probes)
}

fn schematic(arg: SurfaceArg, env: &TerminalEnv) -> SurfaceKind {
    resolve_surface(arg, &probe(arg, env).0).unwrap().kind()
}

fn layout(arg: SurfaceArg, env: &TerminalEnv) -> SurfaceKind {
    let caps = probe(arg, env).0;
    resolve_pnr_surface_with_env(arg, &caps, env)
        .unwrap()
        .kind()
}

/// The `vde` terminal observed on 2026-12-17.
const VDE: &[(&str, &str)] = &[
    ("TERM", "xterm-256color"),
    ("COLORTERM", "truecolor"),
    ("VTE_VERSION", "5204"),
    ("DISPLAY", ":1"),
    ("SSH_CONNECTION", ""),
    ("TMUX", ""),
    ("STY", ""),
    ("TERM_PROGRAM", ""),
];

#[test]
fn vte_5204_with_empty_vars_skips_the_probe_and_keeps_truecolor() {
    let env = unix(VDE);
    assert_eq!(env.vte_version, Some(5204));
    assert!(!env.in_mux && !env.remote && !env.basic_term && !env.is_dumb);
    assert!(env.truecolor);
    assert!(!env.allow_auto_gfx && !env.sync_update);
    assert_eq!(probe(SurfaceArg::Auto, &env).1, 0);
    assert_eq!(schematic(SurfaceArg::Auto, &env), SurfaceKind::Box);
    assert_eq!(layout(SurfaceArg::Auto, &env), SurfaceKind::HalfBlock);

    let arg = resolve_surface_arg(None, Some("braille"), |w| panic!("warned: {w}"));
    assert_eq!(arg, SurfaceArg::Braille);
    assert_eq!(schematic(arg, &env), SurfaceKind::Braille);
    assert_eq!(layout(arg, &env), SurfaceKind::Braille);
}

#[test]
fn ssh_forwarding_xterm_kitty_never_probes_on_auto() {
    let env = unix(&[("SSH_CONNECTION", "1 2 3 4"), ("TERM", "xterm-kitty")]);
    assert!(env.remote && env.truecolor);
    assert!(!env.allow_auto_gfx && !env.sync_update);
    assert_eq!(probe(SurfaceArg::Auto, &env).1, 0);
    // An explicit graphics surface still asks.
    assert_eq!(probe(SurfaceArg::Kitty, &env).1, 1);
    for key in ["SSH_TTY", "SSH_CLIENT"] {
        assert!(unix(&[(key, "x"), ("TERM", "xterm-kitty")]).remote, "{key}");
    }
}

#[test]
fn screen_and_tmux_terms_count_as_a_multiplexer() {
    for vars in [
        &[("STY", "1234.pts"), ("TERM", "xterm-256color")][..],
        &[("TERM", "screen-256color")],
        &[("TERM", "tmux-256color")],
        &[("TERM_PROGRAM", "tmux"), ("TERM", "xterm-256color")],
    ] {
        let env = unix(vars);
        assert!(env.in_mux && !env.allow_auto_gfx, "{vars:?}");
        let (caps, probes) = probe(SurfaceArg::Auto, &env);
        assert!(caps.in_tmux && probes == 0, "{vars:?}");
    }
    assert!(!unix(&[("TMUX", ""), ("TERM", "xterm")]).in_mux);
}

#[test]
fn windows_without_term_is_a_full_terminal_but_dumb_is_not() {
    let wt = env_on(true, &[]);
    assert!(!wt.basic_term && !wt.is_dumb);
    assert!(wt.allow_auto_gfx && wt.truecolor && wt.sync_update);
    assert_eq!(probe(SurfaceArg::Auto, &wt).1, 1);

    let dumb = env_on(true, &[("TERM", "DUMB")]);
    assert!(dumb.basic_term && dumb.is_dumb);
    assert!(!dumb.allow_auto_gfx && !dumb.truecolor && !dumb.sync_update);
    for arg in [SurfaceArg::Auto, SurfaceArg::Kitty, SurfaceArg::Sixel] {
        assert_eq!(probe(arg, &dumb).1, 0, "{arg:?}");
    }
    assert_eq!(layout(SurfaceArg::Auto, &dumb), SurfaceKind::Box);
}

#[test]
fn plain_unix_terminals_keep_box_and_skip_the_probe() {
    for vars in [
        &[][..],
        &[("TERM", "xterm")],
        &[("TERM", "vt100")],
        &[("TERM", "rxvt-unicode")],
    ] {
        let env = unix(vars);
        assert!(!env.allow_auto_gfx && !env.truecolor, "{vars:?}");
        assert_eq!(probe(SurfaceArg::Auto, &env).1, 0, "{vars:?}");
        assert_eq!(layout(SurfaceArg::Auto, &env), SurfaceKind::Box, "{vars:?}");
    }
    assert!(unix(&[]).basic_term && !unix(&[("TERM", "xterm")]).basic_term);
    // A basic terminal is not probed even for an explicit graphics surface.
    assert_eq!(probe(SurfaceArg::Sixel, &unix(&[("TERM", "vt100")])).1, 0);
}

#[test]
fn local_graphics_terminals_probe_and_wezterm_konsole_lose_kitty() {
    for vars in [
        &[("KITTY_WINDOW_ID", "1"), ("TERM", "xterm-kitty")][..],
        &[("GHOSTTY_RESOURCES_DIR", "/x"), ("TERM", "xterm-ghostty")],
    ] {
        let env = unix(vars);
        assert!(
            env.allow_auto_gfx && env.truecolor && env.sync_update,
            "{vars:?}"
        );
        assert!(!env.reject_kitty, "{vars:?}");
        let (caps, probes) = probe(SurfaceArg::Auto, &env);
        assert!(probes == 1 && caps.kitty, "{vars:?}");
    }

    let wezterm = unix(&[("TERM_PROGRAM", "WezTerm"), ("TERM", "xterm-256color")]);
    assert!(wezterm.reject_kitty && wezterm.truecolor && !wezterm.allow_auto_gfx);
    assert_eq!(probe(SurfaceArg::Auto, &wezterm).1, 0);
    let (caps, probes) = probe(SurfaceArg::Kitty, &wezterm);
    assert!(probes == 1 && !caps.kitty && caps.sixel);

    let konsole = unix(&[("TERM_PROGRAM", "konsole"), ("TERM", "xterm-256color")]);
    assert!(konsole.reject_kitty && !konsole.allow_auto_gfx);
    assert!(unix(&[("KONSOLE_VERSION", "230804"), ("TERM", "xterm-256color")]).reject_kitty);
}

#[test]
fn explicit_surface_beats_sililand_surface_and_bad_values_warn_once() {
    let resolve = |cli, env: Option<&str>| {
        let mut warnings = Vec::new();
        let arg = resolve_surface_arg(cli, env, |w| warnings.push(w.to_string()));
        (arg, warnings)
    };
    let quiet = |arg| (arg, Vec::<String>::new());
    assert_eq!(
        resolve(Some(SurfaceArg::Auto), Some("braille")),
        quiet(SurfaceArg::Auto)
    );
    assert_eq!(resolve(None, Some("braille")), quiet(SurfaceArg::Braille));
    assert_eq!(
        resolve(None, Some(" HalfBlock ")),
        quiet(SurfaceArg::HalfBlock)
    );
    assert_eq!(resolve(None, Some("")), quiet(SurfaceArg::Auto));
    assert_eq!(resolve(None, None), quiet(SurfaceArg::Auto));
    let (arg, warnings) = resolve(None, Some("bogus"));
    assert_eq!(arg, SurfaceArg::Auto);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("SILILAND_SURFACE") && warnings[0].contains("bogus"));
}

#[test]
fn rgb_maps_to_the_nearest_cube_or_gray_index() {
    assert_eq!(rgb_to_ansi256(0, 0, 0), 16);
    assert_eq!(rgb_to_ansi256(255, 255, 255), 231);
    assert_eq!(rgb_to_ansi256(255, 0, 0), 196);
    assert_eq!(rgb_to_ansi256(95, 135, 175), 67);
    assert_eq!(rgb_to_ansi256(0, 255, 0), 46);
    assert_eq!(rgb_to_ansi256(128, 128, 128), 244);
    assert_eq!(rgb_to_ansi256(8, 8, 8), 232);
    assert_eq!(rgb_to_ansi256(238, 238, 238), 255);
    assert_eq!(rgb_to_ansi256(14, 16, 22), 233);
}

#[test]
fn downgrade_rewrites_rgb_but_keeps_kitty_placeholder_foreground() {
    let mut buf = Buffer::empty(Rect::new(0, 0, 3, 1));
    let kitty_fg = Color::Rgb(0x00, 0x53, 0x49);
    buf[(0, 0)]
        .set_symbol("x")
        .set_fg(Color::Rgb(255, 0, 0))
        .set_bg(Color::Rgb(128, 128, 128));
    buf[(1, 0)]
        .set_symbol("\u{10EEEE}")
        .set_fg(kitty_fg)
        .set_bg(Color::Rgb(0, 0, 0));
    buf[(2, 0)]
        .set_symbol("\x1b_Ga=d,d=I,i=1\x1b\\\u{10EEEE}")
        .set_fg(kitty_fg)
        .set_bg(Color::Blue);
    let mut plain = buf.clone();

    downgrade_buffer_colors(&mut buf, false);
    assert_eq!(buf[(0, 0)].fg, Color::Indexed(196));
    assert_eq!(buf[(0, 0)].bg, Color::Indexed(244));
    assert_eq!(buf[(1, 0)].fg, kitty_fg);
    assert_eq!(buf[(1, 0)].bg, Color::Indexed(16));
    assert_eq!(buf[(2, 0)].fg, kitty_fg);
    assert_eq!(buf[(2, 0)].bg, Color::Blue);

    downgrade_buffer_colors(&mut plain, true);
    assert_eq!(plain[(0, 0)].fg, Color::Reset);
    assert_eq!(plain[(0, 0)].bg, Color::Reset);
    assert_eq!(plain[(1, 0)].fg, kitty_fg);
    assert_eq!(plain[(1, 0)].bg, Color::Reset);
}
