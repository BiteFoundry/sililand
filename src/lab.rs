//! Built-in zero-setup ASIC learning studio (`sililand lab`).
//!
//! Six curated lessons walk from RTL + live VCD simulation through RTL vs.
//! gate-level comparison, STA/SDC/SDF timing, StarRC SPEF + DEF parasitics,
//! OASIS tapeout + DRC, and full-stack ASIC overlays — all parsed purely in
//! memory with zero temporary files or external `fixtures/` directory.

use std::fmt::Write;

use anyhow::{Result, bail};

use crate::ir::Design;
use crate::phys::{CrossProbeMap, PhysicalLayout};
use crate::tui::ViewerOptions;
use crate::verilog::parse_verilog_str;

const ALU_RTL_V: &str = include_str!("../fixtures/verilog/02_alu_hier.v");

/// Compact teaching card shown at the top of the Inspector during a lab session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabGuide {
    pub id: u8,
    pub slug: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub try_keys: &'static [(&'static str, &'static str)],
}

/// Static catalog metadata for one built-in lab lesson.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabLesson {
    pub guide: LabGuide,
    /// `true` for physical-layout lessons (4-6) so `--surface auto` uses
    /// `HalfBlock` instead of monochrome `Box` when Kitty/Sixel is unavailable.
    pub prefers_color_surface: bool,
}

/// Ready-to-launch scene domain for one lesson.
///
/// Lesson 2 (`compare`) uses `Schematic(rtl)` paired with
/// `options.compare = Some((gate, gate_top))` so `App::with_surface` +
/// `apply_options` calls `set_compare` once with no duplicate `CompareMap`.
/// `PhysicalLayout` is boxed to avoid `clippy::large_enum_variant`.
pub enum LessonPayload {
    Schematic(Design),
    Layout {
        phys: Box<PhysicalLayout>,
        rtl: Option<(Design, CrossProbeMap)>,
    },
}

/// Fully parsed in-memory lesson ready for [`crate::tui::App::from_lab_lesson`].
pub struct LoadedLesson {
    pub lesson: &'static LabLesson,
    pub payload: LessonPayload,
    pub options: ViewerOptions,
}

/// The 6 built-in ASIC learning lessons, ordered from RTL simulation to full-stack signoff.
pub const LAB_LESSONS: [LabLesson; 6] = [
    LabLesson {
        guide: LabGuide {
            id: 1,
            slug: "rtl-sim",
            title: "RTL Schematic & Live VCD",
            summary: "RTL hierarchy + VCD sim",
            try_keys: &[
                ("W", "Toggle wave dock"),
                (", / ;", "Step VCD time"),
                ("n → B/F", "Select & cone"),
                ("n → Enter", "Drill down"),
            ],
        },
        prefers_color_surface: false,
    },
    LabLesson {
        guide: LabGuide {
            id: 2,
            slug: "compare",
            title: "RTL ↔ Gate-Level Compare",
            summary: "RTL vs synthesized gates",
            try_keys: &[
                ("n / N", "Step & match"),
                ("P", "Toggle PG pins"),
                ("Tab → n → B/F", "Gate cone"),
                ("v", "Cycle Split/Gate"),
            ],
        },
        prefers_color_surface: false,
    },
    LabLesson {
        guide: LabGuide {
            id: 3,
            slug: "sta",
            title: "Static Timing (STA/SDC/SDF)",
            summary: "STA paths, SDC & SDF",
            try_keys: &[
                ("{ / }", "Cycle STA paths"),
                ("t", "Toggle crit path"),
                ("x", "Toggle clock net"),
                ("P", "Toggle PG pins"),
            ],
        },
        prefers_color_surface: false,
    },
    LabLesson {
        guide: LabGuide {
            id: 4,
            slug: "rc",
            title: "Parasitic RC (SPEF + DEF)",
            summary: "DEF + LEF + SPEF RC heat",
            try_keys: &[
                ("w", "Toggle RC heat"),
                ("n → c", "Select & center"),
                ("D", "Toggle die / CAD"),
                ("v", "Split/Layout/RTL"),
            ],
        },
        prefers_color_surface: true,
    },
    LabLesson {
        guide: LabGuide {
            id: 5,
            slug: "tapeout",
            title: "OASIS Tapeout & DRC Check",
            summary: "OASIS + .map + DRC rules",
            try_keys: &[
                ("( / )", "Jump DRC error"),
                ("V", "Toggle DRC layer"),
                ("D", "Toggle die / CAD"),
                ("< / >", "Step cell depth"),
            ],
        },
        prefers_color_surface: true,
    },
    LabLesson {
        guide: LabGuide {
            id: 6,
            slug: "full",
            title: "Full-Stack ASIC Overlays",
            summary: "DEF+RTL+STA+RC+DRC+VCD",
            try_keys: &[
                ("W , ;", "Wave & time step"),
                ("{ } w", "STA & RC heatmap"),
                ("( ) V", "Jump/toggle DRC"),
                ("P D T", "PG, die & labels"),
            ],
        },
        prefers_color_surface: true,
    },
];

/// Resolves a 1-based lesson number (`1`–`6`) or case-insensitive slug to its catalog entry.
pub fn find_lesson(spec: &str) -> Result<&'static LabLesson> {
    let trimmed = spec.trim();
    if let Ok(id) = trimmed.parse::<u8>()
        && let Some(lesson) = LAB_LESSONS.iter().find(|l| l.guide.id == id)
    {
        return Ok(lesson);
    }
    if let Some(lesson) = LAB_LESSONS
        .iter()
        .find(|l| l.guide.slug.eq_ignore_ascii_case(trimmed))
    {
        return Ok(lesson);
    }
    let slugs: Vec<&str> = LAB_LESSONS.iter().map(|l| l.guide.slug).collect();
    bail!(
        "unknown lab lesson `{trimmed}`: choose 1-{} or one of {} (run `sililand lab --list`)",
        LAB_LESSONS.len(),
        slugs.join(", "),
    )
}

/// Formats the 6 built-in lessons and quick invocation examples for `sililand lab --list`.
pub fn format_lesson_list() -> String {
    let mut out = String::from("Built-in ASIC Learning Lab lessons:\n\n");
    for lesson in &LAB_LESSONS {
        let g = &lesson.guide;
        let _ = writeln!(
            out,
            "  [{}] {:<8} {:<29} {}",
            g.id, g.slug, g.title, g.summary
        );
    }
    out.push_str(
        "\nRun:\n  sililand lab         Open the interactive lesson picker\n  sililand lab 1       Start Lesson 1 directly\n  sililand lab full    Start Lesson 6 (all overlays pre-loaded)\n",
    );
    out
}

/// Loads one built-in lesson purely in memory by 1-based ID (`1..=6`).
///
/// L3.0 contract stub: returns the requested lesson's catalog entry backed by
/// the embedded RTL schematic until Track L3-A wires all 6 full lesson loaders.
pub fn load_lesson(id: u8) -> Result<LoadedLesson> {
    let Some(lesson) = LAB_LESSONS.iter().find(|l| l.guide.id == id) else {
        bail!(
            "invalid lab lesson id {id}: expected 1..={}",
            LAB_LESSONS.len()
        );
    };
    let design = parse_verilog_str(ALU_RTL_V, "02_alu_hier.v", None)?;
    Ok(LoadedLesson {
        lesson,
        payload: LessonPayload::Schematic(design),
        options: ViewerOptions::default(),
    })
}
