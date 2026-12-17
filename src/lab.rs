//! Built-in zero-setup ASIC learning studio (`sililand lab`).
//!
//! Ten curated lessons walk from RTL + live VCD simulation through RTL vs.
//! gate-level comparison, STA/SDC/SDF timing, StarRC SPEF + DEF parasitics,
//! OASIS tapeout + DRC, full-stack ASIC overlays, a live gate-level sandbox,
//! a metal-stack cross-section, a multi-file RV32I hierarchy and a live mini
//! place & route — all parsed purely in memory with zero temporary files or
//! external `fixtures/` directory.

use std::fmt::Write;
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, bail};

use crate::ir::{Design, ModuleId};
use crate::liberty::{parse_liberty_str, parse_liberty_str_with_seq};
use crate::phys::techmap::{from_map, from_tf};
use crate::phys::{
    CrossProbeMap, PhysicalLayout, parse_def_with_stack, parse_drc, parse_lef_str,
    parse_oasis_with_stack, parse_spef,
};
use crate::sim::SimMetadata;
use crate::sta::{
    CtsReport, StaBundle, TimingAudit, TimingReport, parse_sdc, parse_sdf, parse_timing_with_audit,
};
use crate::tui::ViewerOptions;
use crate::vcd::{VcdData, parse_vcd};
use crate::verilog::{
    parse_verilog_str, parse_verilog_str_with_sim_meta, parse_verilog_strs,
    parse_verilog_strs_with_sim_meta,
};

const ALU_RTL_V: &str = include_str!("../fixtures/verilog/02_alu_hier.v");
const ALU_SYN_VG: &str = include_str!("../fixtures/synopsys/alu_syn.vg");
const MINI_STDCELL_LIB: &str = include_str!("../fixtures/synopsys/mini_stdcell.lib");
const ALU_SIM_VCD: &str = include_str!("../fixtures/synopsys/alu_sim.vcd");
pub(crate) const ALU_TIMING_RPT: &str = include_str!("../fixtures/synopsys/alu_timing.rpt");
const ALU_SDC: &str = include_str!("../fixtures/synopsys/alu.sdc");
const ALU_SDF: &str = include_str!("../fixtures/synopsys/alu.sdf");
const ALU_SPEF: &str = include_str!("../fixtures/synopsys/alu.spef");
const ALU_ICC2_DEF: &str = include_str!("../fixtures/synopsys/alu_icc2.def");
const ALU_SKY130_LEF: &str = include_str!("../fixtures/layout/alu_sky130.lef");
const MINI_PDK_TF: &str = include_str!("../fixtures/synopsys/mini_pdk.tf");
const MINI_PDK_MAP: &str = include_str!("../fixtures/synopsys/mini_pdk.map");
const ALU_TOP_OAS: &[u8] = include_bytes!("../fixtures/synopsys/alu_top.oas");
const ALU_DRC_RVE: &str = include_str!("../fixtures/synopsys/alu_drc.rve");

/// Lesson 9's mini RV32I core as `(name, src)`, in the order a directory
/// load reads its files.
const RV32I_FILES: [(&str, &str); 4] = [
    (
        "ex_stage.v",
        include_str!("../fixtures/verilog/04_rv32i_mini/ex_stage.v"),
    ),
    (
        "id_stage.v",
        include_str!("../fixtures/verilog/04_rv32i_mini/id_stage.v"),
    ),
    (
        "if_stage.v",
        include_str!("../fixtures/verilog/04_rv32i_mini/if_stage.v"),
    ),
    (
        "rv32i_top.v",
        include_str!("../fixtures/verilog/04_rv32i_mini/rv32i_top.v"),
    ),
];

/// Compact teaching card shown at the top of the Inspector during a lab session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabGuide {
    pub id: u8,
    pub slug: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub try_keys: &'static [(&'static str, &'static str)],
}

impl LabGuide {
    /// The lesson's missions, each checked off when its action really
    /// happens; bit `i` of the session's mask is mission `i`.
    pub fn missions(&self) -> &'static [LabMission] {
        (usize::from(self.id).checked_sub(1))
            .and_then(|i| MISSIONS.get(i))
            .map_or(&[], |m| m)
    }
}

/// What a lab mission waits for: an action that really happened, from a
/// key, a click or the command palette alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissionGoal {
    OpenWaveform,
    StepVcd,
    MakeCone,
    GateCone,
    DrillDown,
    MoveSelection,
    TogglePg,
    CycleView,
    StepStaPath,
    ToggleTiming,
    ToggleClock,
    ToggleRc,
    CenterOpposite,
    ToggleDie,
    JumpDrc,
    ToggleDrc,
    StepDepth,
    DriveInput,
    StepClock,
    MoveCutCursor,
    SlideCut,
    RotateCut,
    GoUp,
    OpenSearch,
    PnrTogglePlay,
    PnrStep,
    PnrHeatmap,
}

/// One checkable step of a lesson, its key and a label of at most 16 columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabMission {
    pub key_hint: &'static str,
    pub label: &'static str,
    pub goal: MissionGoal,
}

const fn mission(key_hint: &'static str, label: &'static str, goal: MissionGoal) -> LabMission {
    LabMission {
        key_hint,
        label,
        goal,
    }
}

use MissionGoal as G;

/// The missions of lessons 1 to 10.
const MISSIONS: [&[LabMission]; 10] = [
    &[
        mission("W", "Open waveform", G::OpenWaveform),
        mission(", ;", "Step VCD time", G::StepVcd),
        mission("B/F", "Build a cone", G::MakeCone),
        mission("Enter", "Drill down", G::DrillDown),
    ],
    &[
        mission("n/N", "Select an item", G::MoveSelection),
        mission("P", "Toggle PG pins", G::TogglePg),
        mission("B/F", "Gate-side cone", G::GateCone),
        mission("v", "Cycle the view", G::CycleView),
    ],
    &[
        mission("{ }", "Step STA path", G::StepStaPath),
        mission("t", "Timing overlay", G::ToggleTiming),
        mission("x", "Clock overlay", G::ToggleClock),
        mission("P", "Toggle PG pins", G::TogglePg),
    ],
    &[
        mission("w", "Toggle RC heat", G::ToggleRc),
        mission("c", "Center opposite", G::CenterOpposite),
        mission("D", "Die / CAD view", G::ToggleDie),
        mission("v", "Cycle the view", G::CycleView),
    ],
    &[
        mission("( )", "Jump to DRC", G::JumpDrc),
        mission("V", "DRC overlay", G::ToggleDrc),
        mission("D", "Die / CAD view", G::ToggleDie),
        mission("< >", "Step cell depth", G::StepDepth),
    ],
    &[
        mission(", ;", "Step VCD time", G::StepVcd),
        mission("{ }", "Step STA path", G::StepStaPath),
        mission("( )", "Jump to DRC", G::JumpDrc),
        mission("P", "Toggle PG pins", G::TogglePg),
    ],
    &[
        mission("Space", "Drive an input", G::DriveInput),
        mission(".", "Step the clock", G::StepClock),
        mission("B/F", "Build a cone", G::MakeCone),
        mission("P", "Toggle PG pins", G::TogglePg),
    ],
    &[
        mission("h/l", "Move xsec cursor", G::MoveCutCursor),
        mission("j/k", "Slide cutline", G::SlideCut),
        mission("r", "Rotate 90°", G::RotateCut),
        mission("w", "Toggle RC heat", G::ToggleRc),
    ],
    &[
        mission("Enter", "Drill into core", G::DrillDown),
        mission("u", "Go up a level", G::GoUp),
        mission("/", "Search design", G::OpenSearch),
        mission("B/F", "Build a cone", G::MakeCone),
    ],
    &[
        mission("Space", "Play / pause run", G::PnrTogglePlay),
        mission(".", "Step one frame", G::PnrStep),
        mission("t", "Congestion layer", G::PnrHeatmap),
        mission("v", "Cycle the view", G::CycleView),
    ],
];

/// Static catalog metadata for one built-in lab lesson.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabLesson {
    pub guide: LabGuide,
    /// `true` for physical-layout and P&R lessons (4-6, 8, 10) so `--surface
    /// auto` uses `HalfBlock` instead of monochrome `Box` when Kitty/Sixel is
    /// unavailable.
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

/// The 10 built-in ASIC learning lessons, ordered from RTL simulation to
/// full-stack signoff, then hands-on simulation, the metal stack, a CPU
/// hierarchy and place & route.
pub const LAB_LESSONS: [LabLesson; 10] = [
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
    LabLesson {
        guide: LabGuide {
            id: 7,
            slug: "sandbox",
            title: "Live Gate-Level Sandbox",
            summary: "Live sim (Q0,Q1)=(1,0)",
            try_keys: &[
                ("Space", "Toggle input bit"),
                (".", "Step the clock"),
                ("Enter", "Type a value"),
                ("r / R", "Seed / all X"),
            ],
        },
        prefers_color_surface: false,
    },
    LabLesson {
        guide: LabGuide {
            id: 8,
            slug: "xsec",
            title: "3D Metal Stack Cross-Section",
            summary: "M1-Via-M2-Via2-M3 + RC",
            try_keys: &[
                ("h / l", "Move cursor"),
                ("j / k", "Slide cutline"),
                ("r", "Rotate 90°"),
                ("w", "Toggle RC heat"),
            ],
        },
        prefers_color_surface: true,
    },
    LabLesson {
        guide: LabGuide {
            id: 9,
            slug: "rv32i",
            title: "RV32I Mini CPU",
            summary: "4-level RTL hierarchy",
            try_keys: &[
                ("n → Enter", "Drill core"),
                ("u", "Up a level"),
                ("/", "Search RTL"),
                ("n → B/F", "Logic cone"),
            ],
        },
        prefers_color_surface: false,
    },
    LabLesson {
        guide: LabGuide {
            id: 10,
            slug: "pnr",
            title: "Mini Place & Route",
            summary: "Live SA place & A* route",
            try_keys: &[
                ("Space", "Play / pause"),
                (".", "Step frame"),
                ("t", "Congestion"),
                ("v", "Split / RTL"),
            ],
        },
        prefers_color_surface: true,
    },
];

/// Resolves a 1-based lesson number (`1`–`10`) or case-insensitive slug to its catalog entry.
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

/// Formats the 10 built-in lessons and quick invocation examples for `sililand lab --list`.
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
        "\nRun:\n  sililand lab         Open the interactive lesson picker\n  sililand lab 1       Start Lesson 1 directly\n  sililand lab full    Start Lesson 6 (all overlays pre-loaded)\n  sililand lab sandbox Start Lesson 7 (live gate-level sandbox)\n  sililand lab xsec    Start Lesson 8 (metal stack cross-section)\n  sililand lab rv32i   Start Lesson 9 (multi-file RV32I hierarchy)\n  sililand lab pnr     Start Lesson 10 (live mini place & route)\n",
    );
    out
}

/// Loads one built-in lesson purely in memory by 1-based ID (`1..=10`).
pub fn load_lesson(id: u8) -> Result<LoadedLesson> {
    let (payload, options) = match id {
        1 => (
            LessonPayload::Schematic(alu_rtl()?),
            ViewerOptions {
                vcd: Some(alu_vcd()?),
                ..ViewerOptions::default()
            },
        ),
        2 => {
            let rtl = alu_rtl()?;
            let gate = alu_gate()?;
            let gate_top = compare_top(&rtl, &gate)?;
            (
                LessonPayload::Schematic(rtl),
                ViewerOptions {
                    compare: Some((gate, gate_top)),
                    ..ViewerOptions::default()
                },
            )
        }
        3 => (
            LessonPayload::Schematic(alu_gate()?),
            ViewerOptions {
                sta: Some(alu_sta()?),
                ..ViewerOptions::default()
            },
        ),
        4 => {
            let (phys, design, xprobe) = alu_def_split()?;
            (
                LessonPayload::Layout {
                    phys: Box::new(phys),
                    rtl: Some((design, xprobe)),
                },
                ViewerOptions {
                    spef: Some(parse_spef(ALU_SPEF.as_bytes())?),
                    ..ViewerOptions::default()
                },
            )
        }
        5 => {
            let stack = from_map(MINI_PDK_MAP)?;
            let phys = parse_oasis_with_stack(ALU_TOP_OAS, "alu_top.oas", None, &stack)?;
            (
                LessonPayload::Layout {
                    phys: Box::new(phys),
                    rtl: None,
                },
                ViewerOptions {
                    drc: Some(parse_drc(ALU_DRC_RVE)?),
                    ..ViewerOptions::default()
                },
            )
        }
        6 => {
            let (phys, design, xprobe) = alu_def_split()?;
            (
                LessonPayload::Layout {
                    phys: Box::new(phys),
                    rtl: Some((design, xprobe)),
                },
                ViewerOptions {
                    show_pg: false,
                    sta: Some(alu_sta()?),
                    spef: Some(parse_spef(ALU_SPEF.as_bytes())?),
                    drc: Some(parse_drc(ALU_DRC_RVE)?),
                    vcd: Some(alu_vcd()?),
                    ..ViewerOptions::default()
                },
            )
        }
        7 => (
            LessonPayload::Schematic(alu_gate()?),
            ViewerOptions::default(),
        ),
        8 => (
            LessonPayload::Layout {
                phys: Box::new(alu_def()?),
                rtl: None,
            },
            ViewerOptions {
                spef: Some(parse_spef(ALU_SPEF.as_bytes())?),
                drc: Some(parse_drc(ALU_DRC_RVE)?),
                ..ViewerOptions::default()
            },
        ),
        9 => (
            LessonPayload::Schematic(rv32i_rtl()?),
            ViewerOptions::default(),
        ),
        // The gate netlist, placed and routed live on opening.
        10 => (
            LessonPayload::Schematic(alu_gate()?),
            ViewerOptions::default(),
        ),
        _ => bail!(
            "invalid lab lesson id {id}: expected 1..={}",
            LAB_LESSONS.len()
        ),
    };
    Ok(LoadedLesson {
        lesson: &LAB_LESSONS[usize::from(id - 1)],
        payload,
        options,
    })
}

/// What the sandbox (`S`) needs to know of lesson `id`'s designs: the
/// behavioral modules of the RTL, and the flip-flops of the cell library.
pub fn lesson_sim_metadata(id: u8) -> SimMetadata {
    let mut meta = SimMetadata::default();
    match id {
        1 => _ = parse_verilog_str_with_sim_meta(ALU_RTL_V, "02_alu_hier.v", None, &mut meta),
        9 => _ = parse_verilog_strs_with_sim_meta(&RV32I_FILES, None, &mut meta),
        2..=4 | 6 | 7 | 10 => {
            let lib = parse_liberty_str_with_seq(MINI_STDCELL_LIB, "mini_stdcell.lib");
            meta.seq_cells = lib.map(|(_, seq)| seq).unwrap_or_default();
        }
        _ => {}
    }
    meta
}

fn alu_rtl() -> Result<Design> {
    parse_verilog_str(ALU_RTL_V, "02_alu_hier.v", None)
}

fn rv32i_rtl() -> Result<Design> {
    parse_verilog_strs(&RV32I_FILES, None)
}

fn alu_gate() -> Result<Design> {
    let lib = Arc::new(parse_liberty_str(MINI_STDCELL_LIB, "mini_stdcell.lib")?);
    parse_verilog_str(ALU_SYN_VG, "alu_syn.vg", Some(lib))
}

/// The gate module named like the RTL top, else the gate's first top (as `--compare`).
fn compare_top(rtl: &Design, gate: &Design) -> Result<ModuleId> {
    let rtl_top = rtl.primary_top().map(|m| &rtl.module(m).name);
    (gate.modules.iter())
        .find(|m| !m.kind.is_leaf() && Some(&m.name) == rtl_top)
        .map(|m| m.id)
        .or_else(|| gate.primary_top())
        .context("alu_syn.vg has no module")
}

/// The clock latencies and parse audit of the timing report of lessons 3
/// and 6, for `Y` and the Inspector.
pub fn lesson_timing_audit(id: u8) -> Option<(CtsReport, TimingAudit)> {
    let (_, cts, audit) = alu_timing().filter(|_| matches!(id, 3 | 6))?;
    Some((cts.clone(), audit.clone()))
}

/// The lab's timing report, parsed once with its clock latencies and audit.
fn alu_timing() -> Option<&'static (TimingReport, CtsReport, TimingAudit)> {
    static PARSED: OnceLock<Option<(TimingReport, CtsReport, TimingAudit)>> = OnceLock::new();
    PARSED
        .get_or_init(|| parse_timing_with_audit(ALU_TIMING_RPT, "alu_timing.rpt").ok())
        .as_ref()
}

fn alu_sta() -> Result<StaBundle> {
    let timing = alu_timing().context("alu_timing.rpt does not parse")?;
    Ok(StaBundle {
        timing: Some(timing.0.clone()),
        sdc: Some(parse_sdc(ALU_SDC, "alu.sdc")?),
        sdf: Some(parse_sdf(ALU_SDF, "alu.sdf")?),
    })
}

/// The ICC2 DEF on its LEF and tech file.
fn alu_def() -> Result<PhysicalLayout> {
    let stack = from_tf(MINI_PDK_TF)?;
    let lef = parse_lef_str(ALU_SKY130_LEF)?;
    parse_def_with_stack(ALU_ICC2_DEF, "alu_icc2", Some(&lef), &stack)
}

/// [`alu_def`] beside the gate netlist it cross-probes.
fn alu_def_split() -> Result<(PhysicalLayout, Design, CrossProbeMap)> {
    let phys = alu_def()?;
    let design = alu_gate()?;
    let top = design.primary_top().context("alu_syn.vg has no top")?;
    let xprobe = CrossProbeMap::build(&design, top, &phys);
    Ok((phys, design, xprobe))
}

fn alu_vcd() -> Result<VcdData> {
    parse_vcd(ALU_SIM_VCD.as_bytes())
}
