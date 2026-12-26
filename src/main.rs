//! `pcb`: takes a KiCad board from a schematic to a JLCPCB order. See DESIGN.md.

mod art;
mod board;
mod check;
mod circuit;
mod contract;
mod copper;
mod corridor;
mod diff;
mod drawing;
mod doctor;
mod easyeda;
mod fab;
mod edit;
mod erc;
mod footprint;
mod freerouting;
mod gates;
mod gerber;
mod gate;
mod hyp;
mod kicad;
mod length;
mod mechanical;
mod tune;
mod netlist;
mod parts;
mod paste;
mod place;
mod place_audit;
mod project;
mod quality;
mod release;
mod review_packet;
mod import_tscircuit;
mod render;
mod route;
mod scaffold;
mod sch;
mod pathfinder;
mod sexpr;
mod shove;
mod si_pi;
mod sim;
mod stackup;
mod stamp;
mod symbol;
mod sync;
mod tidy;
mod zone;

use anyhow::{Context, Result, bail};
use board::Board;
use clap::{Parser, Subcommand};
use contract::{Outcome, Warning};
use serde_json::json;

#[derive(Parser)]
#[command(name = "pcb", version, about = "Takes a KiCad board from a schematic to a JLCPCB order")]
struct Cli {
    /// Print one JSON object instead of the human summary.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Parse a .kicad_pcb and write it back; fails unless the output is byte-identical.
    Roundtrip { board: String },
    /// Summary of the board, or details of one part (--ref) or net (--net).
    Info {
        board: String,
        #[arg(long = "ref")]
        reference: Option<String>,
        #[arg(long)]
        net: Option<String>,
    },
    /// Write a KiCad 10 board from a tscircuit circuit JSON (outline, nets, footprints, tracks, vias).
    ImportTscircuit {
        circuit_json: String,
        /// Copper layers to write (default: the circuit JSON's num_layers).
        #[arg(long)]
        layers: Option<u32>,
        /// Nets whose traces may end on another net's port (comma-separated), for a net tie drawn as a trace.
        #[arg(long, default_value = "")]
        allow_cross_net: String,
        #[arg(long, short)]
        out: String,
    },
    /// Route inside one region with Freerouting; items wholly outside it are locked and left byte-identical.
    /// KiCad DRC runs before and after; with any new violation the result goes to `<out>.rejected.kicad_pcb`
    /// and the output is not touched.
    Route {
        board: String,
        /// x0,y0,x1,y1 in mm (KiCad coordinates).
        #[arg(long)]
        region: String,
        /// Comma-separated nets to keep from the router's result (default: all).
        #[arg(long, default_value = "")]
        nets: String,
        #[arg(long, default_value_t = 30)]
        passes: u32,
        /// Freerouting jar.
        #[arg(long, env = "PCB_FREEROUTING_JAR")]
        freerouting: String,
        /// Java 25 or later, which runs Freerouting.
        #[arg(long, env = "PCB_JAVA", default_value = "java")]
        java: String,
        /// Work directory for the DSN, session and logs.
        #[arg(long, default_value = "pcb_work")]
        work: String,
        /// Nets whose unlocked copper wholly inside the region is removed and routed again: a comma-separated
        /// list, "all" or "none". Ripped nets are always kept from the result.
        #[arg(long, default_value = "none")]
        rip: String,
        /// Copper layers the router may use.
        #[arg(long, default_value = "F.Cu,B.Cu")]
        layers: String,
        /// Seconds before Freerouting is stopped.
        #[arg(long, default_value_t = 900)]
        timeout: u64,
        /// NET=MM: route NET at this width instead of its usual (most common) one; repeat for more nets.
        #[arg(long = "width")]
        width: Vec<String>,
        /// pcb edit operations (JSON) applied before routing: parts moved or copper placed where the router cannot
        /// find room. Checked as edits; their copper is kept; the whole result is gated once against the input.
        #[arg(long)]
        prewire: Option<String>,
        /// Leave the copper zones out of what the router sees, so it routes their nets as tracks too
        #[arg(long)]
        no_zones: bool,
        /// Most Freerouting runs to make, stopping at the first that leaves no net open. pcb keeps the run with the
        /// fewest open nets. Each run after the first lists the nets in another order, which changes what the router
        /// leaves open
        #[arg(long, default_value_t = 1)]
        attempts: u32,
        /// pcb.toml, or the folder holding it. Its `[nets.X] class = "critical"` nets are never ripped or laid by
        /// the router, and all must be fully connected before it runs. Its other nets are routed at their
        /// `width_mm`, or at the IPC-2221 width for their `current_a` where that is wider than their tracks.
        #[arg(long)]
        project: Option<String>,
        /// Route in two stages: the first copper layer of --layers alone, then every layer for the nets still open.
        /// On two layers this keeps the bottom for ground and short crossings.
        #[arg(long)]
        staged: bool,
        /// With --staged: the longest run a net may take on the other layers, in mm; a longer one rejects the result.
        #[arg(long)]
        max_cross_mm: Option<f64>,
        /// Output board (default: overwrite the input).
        #[arg(long, short)]
        out: Option<String>,
    },
    /// Check the pinned tool versions (KiCad 10.0.8, Freerouting 2.5.0 on Java 25) and the tool behaviours pcb relies on.
    Doctor {
        /// Freerouting jar.
        #[arg(long, env = "PCB_FREEROUTING_JAR")]
        freerouting: Option<String>,
        /// Java that runs Freerouting.
        #[arg(long, env = "PCB_JAVA", default_value = "java")]
        java: String,
        /// Work directory for the self-test files.
        #[arg(long, default_value = "pcb_work/doctor")]
        work: String,
    },
    /// Explicit changes from a JSON list: add_track, add_via, move_via, delete, set_width, move_footprint. Each names
    /// its target and what it expects there; the result goes through the write gate (KiCad DRC before and after).
    Edit {
        board: String,
        /// The operations: a JSON file, or - for standard input.
        #[arg(long)]
        ops: String,
        /// Work directory for the DRC reports.
        #[arg(long, default_value = "pcb_work/edit")]
        work: String,
        /// Output board (default: overwrite the input).
        #[arg(long, short)]
        out: Option<String>,
        /// pcb.toml, or the folder holding it. A via or track the edit leaves hanging on a net with a `[[zone]]`
        /// there is accepted, for ground vias laid before `pcb zone` makes the pour they land on (mark them
        /// `free`); `pcb check` still reports any the pour does not reach.
        #[arg(long)]
        project: Option<String>,
    },
    /// What changed between two boards (files, or git revisions as REV:path): footprints, copper per net, nets.
    Diff {
        a: String,
        b: String,
        /// Also write a PNG of the second board with the changed nets highlighted.
        #[arg(long)]
        png: Option<String>,
    },
    /// Write a starter pcb.toml for a board: name, layer count, fab rule set, and nets routed wider than usual.
    Init {
        board: String,
        /// Project name (default: the board file's stem).
        #[arg(long)]
        name: Option<String>,
        /// Where to write it (default: pcb.toml beside the board). An existing file is refused.
        #[arg(long, short)]
        out: Option<String>,
    },
    /// A new project folder, one repository per project: pcb.toml with the fab, finish, assembly service and route
    /// quality limits set, the records (README, NOTES, CHANGELOG, VERSION, TAGS.tsv, CHECKSUMS), agent instructions,
    /// the release workflow and the standard folders. No board is made: draw the schematic, then `pcb sync`
    New {
        /// Project name: lower-case letters, digits and hyphens. Also the repository's name.
        name: String,
        /// Folder to write (default: NAME in the current folder). Must be absent or empty.
        #[arg(long)]
        dir: Option<String>,
        #[arg(long, default_value_t = 2)]
        layers: u32,
        /// Board size for a rectangular outline, WxH in mm; edit [outline] for another shape.
        #[arg(long, default_value = "50x50")]
        size: String,
        /// Solder mask colour.
        #[arg(long, default_value = "green")]
        mask: String,
    },
    /// Build the zones pcb.toml describes (keep-outs, planes and pours, power fills, net ties, pad overrides,
    /// stitching vias) and write the board through the gate, with the owner's DRC allowances. Zones an earlier run
    /// made are replaced; others are kept
    Zone {
        /// pcb.toml, or the folder holding it
        #[arg(long, default_value = ".")]
        project: String,
        /// Work directory for the fills and DRC reports
        #[arg(long, default_value = "pcb_work/zone")]
        work: String,
        /// Output board (default: overwrite the project's board)
        #[arg(short, long)]
        out: Option<String>,
    },
    /// Artwork from pcb.toml [[art]] (GeoJSON polygons) as board graphics on silkscreen, mask or copper, written
    /// through the gate. An earlier run's artwork is replaced
    Art {
        /// pcb.toml, or the folder holding it
        #[arg(long, default_value = ".")]
        project: String,
        #[arg(long, default_value = "pcb_work/art")]
        work: String,
        /// Output board (default: overwrite the project's board)
        #[arg(short, long)]
        out: Option<String>,
    },
    /// Paste rules from pcb.toml [[paste]] (windows on an exposed pad, pin in paste on a plated pad), applied to
    /// the footprints and written through the gate. An earlier run's rules are undone first
    Paste {
        /// pcb.toml, or the folder holding it
        #[arg(long, default_value = ".")]
        project: String,
        #[arg(long, default_value = "pcb_work/paste")]
        work: String,
        /// Output board (default: overwrite the project's board)
        #[arg(short, long)]
        out: Option<String>,
    },
    /// The checks before a gate: KiCad DRC with the fab's rule set, track width against current, assembled
    /// parts' side and paste, test points, the board spec against the assembly service, vias in pasted pads,
    /// [[near]] and [[edge]] placement, silkscreen designators and text, and [quality] limits. Findings a pcb.toml
    /// [[waiver]] names do not fail
    Check {
        /// pcb.toml, or the folder holding it
        #[arg(long, default_value = ".")]
        project: String,
        #[arg(long, default_value = "pcb_work/check")]
        work: String,
        /// Also plot the Gerbers and drill files and read them back, as `pcb release` does: connectivity against
        /// the board's nets and DFM against the fab file's limits, without making a release.
        #[arg(long)]
        fab: bool,
    },
    /// Process gates: `status` lists each recorded gate and whether its inputs have changed since; `pass NAME`
    /// records one, only when pcb check finds nothing unwaived
    Gate {
        /// status or pass
        action: String,
        /// The gate to pass
        name: Option<String>,
        /// pcb.toml, or the folder holding it
        #[arg(long, default_value = ".")]
        project: String,
        #[arg(long, default_value = "pcb_work/check")]
        work: String,
    },
    /// The order files from the board: Gerbers and drill files by kicad-cli (zipped), JLCPCB BOM and CPL, and
    /// checksums, into a new or empty folder
    Release {
        /// pcb.toml, or the folder holding it
        #[arg(long, default_value = ".")]
        project: String,
        /// Where the files go (a new or empty folder)
        #[arg(short, long)]
        out: String,
        #[arg(long, default_value = "pcb_work/release")]
        work: String,
    },
    /// Compare two fabrication sets (folders or zips) as shapes, layer by layer and hole by hole, aligned on their
    /// outlines. Every difference must fall in a region the explain file gives a reason for, or the outcome is
    /// rejected. The golden test for a release
    CompareGerbers {
        /// The new set
        a: String,
        /// The set it must match (the files that were ordered)
        b: String,
        /// TOML with [[explain]] entries: layer, side (a, b or both), rect or whole, why
        #[arg(long)]
        explain: Option<String>,
        /// The KiCad board set A was made from, for explanations by zone fill (`zone_net`)
        #[arg(long)]
        board: Option<String>,
        /// Move A onto B by their outlines' centres; without it the sets must share a frame
        #[arg(long)]
        align: bool,
        #[arg(long, default_value = "pcb_work/compare")]
        work: String,
    },
    /// Route quality, measured per net (detours, vias, slivers,
    /// thin power nets, broadside runs) and per pour (small pieces). Limits in `[quality]` make `pcb check` findings.
    Quality {
        /// pcb.toml, or the folder holding it.
        #[arg(long, default_value = ".")]
        project: String,
        /// Nets listed under each heading in the text report.
        #[arg(long, default_value_t = 8)]
        top: usize,
    },
    /// Routed length of each member of the [[length]] groups in pcb.toml, pad to pad along the shortest copper
    /// path, with the via barrels between the layers it uses (from the board's stackup), the copper off that path,
    /// and each member against its group's reference and limits. Rejected when a member is outside them
    Length {
        /// pcb.toml, or the folder holding it.
        #[arg(long, default_value = ".")]
        project: String,
        /// Only this group (its name in pcb.toml)
        #[arg(long)]
        group: Option<String>,
    },
    /// Bring the members of the [[length]] groups into their windows: lower or shorten an over-long member's
    /// serpentines, straighten a run or a layer excursion, reroute a short stretch, or add serpentines to a short
    /// member. Changes only the members' own copper, keeps other nets' copper at the clearance, measures every
    /// change, and writes the result through pcb edit's checks and the gate
    Tune {
        /// pcb.toml, or the folder holding it.
        #[arg(long, default_value = ".")]
        project: String,
        /// Only this group (its name in pcb.toml)
        #[arg(long)]
        group: Option<String>,
        /// Only these members
        #[arg(long, value_delimiter = ',')]
        nets: Vec<String>,
        /// Change locked tracks and vias of the members; what replaces them is locked too
        #[arg(long)]
        unlock: bool,
        /// Write the edit operations to this file (pcb edit's format) and stop: no board is written
        #[arg(long)]
        ops_out: Option<String>,
        #[arg(long, default_value = "pcb_work/tune")]
        work: String,
        /// Output board (default: overwrite the project's board)
        #[arg(short, long)]
        out: Option<String>,
    },
    /// Diagnose open nets: minimum-blocker cut, perpendicular corridor capacity, verdict (clear, shoveable,
    /// rip_or_layer, blocked_locked or saturated), render region and suggested waypoints. Read-only.
    Bottleneck {
        board: String,
        /// Only these nets (comma-separated; default: every open net on the board)
        #[arg(long, value_delimiter = ',')]
        net: Vec<String>,
        /// Copper layers to search (comma-separated; default: all copper layers on the board)
        #[arg(long, value_delimiter = ',')]
        layers: Vec<String>,
        /// Override track width in mm
        #[arg(long)]
        width: Option<f64>,
        /// Override copper clearance in mm
        #[arg(long)]
        clearance: Option<f64>,
        /// Override via diameter in mm
        #[arg(long)]
        via: Option<f64>,
        /// Override via drill diameter in mm
        #[arg(long)]
        drill: Option<f64>,
        /// Maximum distance (mm) an unlocked via may shift when judging escape room
        #[arg(long, default_value_t = 2.0)]
        max_shove_mm: f64,
        /// Optional pcb.toml (or folder holding it) for critical nets and per-net widths
        #[arg(long)]
        project: Option<String>,
        /// Treat locked non-critical tracks and vias as movable
        #[arg(long)]
        unlock: bool,
    },
    /// Push-and-shove router, interactive track/via dragger and gap opener. Displaces colliding unlocked copper
    /// within board clearances, emits pcb edit operations, checks joins and gates the result through KiCad DRC.
    Shove {
        board: String,
        /// Route these open nets (comma-separated) with push-and-shove
        #[arg(long, value_delimiter = ',')]
        net: Vec<String>,
        /// Route every open non-critical net (ordered clear, shoveable, rip_or_layer)
        #[arg(long)]
        all: bool,
        /// Explicit waypoints for a single --net: "x,y,layer;x,y,layer;..."
        #[arg(long)]
        waypoints: Option<String>,
        /// Drag one track (by uuid, or "net,layer,x0,y0,x1,y1") to pass through --to
        #[arg(long)]
        drag_track: Option<String>,
        /// Drag one via (by uuid, or "net,x,y") to --to, reconnecting attached tracks
        #[arg(long)]
        drag_via: Option<String>,
        /// Target "x,y" (mm) for --drag-track or --drag-via
        #[arg(long)]
        to: Option<String>,
        /// Spread unlocked tracks around "x,y" (mm) on --layer to open a clear copper slot of --gap mm
        #[arg(long)]
        open_gap: Option<String>,
        /// Copper layer for --open-gap
        #[arg(long)]
        layer: Option<String>,
        /// Clear copper-to-copper slot width in mm for --open-gap
        #[arg(long)]
        gap: Option<f64>,
        /// Spread normal axis for --open-gap: x, y or auto
        #[arg(long, default_value = "auto")]
        axis: String,
        /// Copper layers allowed for routing and crossing walkarounds (default: all board copper layers)
        #[arg(long, value_delimiter = ',')]
        layers: Vec<String>,
        /// Override route track width in mm
        #[arg(long)]
        width: Option<f64>,
        /// Minimum neck-down track width in mm when nominal width cannot exit a fine-pitch pad
        #[arg(long)]
        min_width: Option<f64>,
        /// Override copper clearance in mm
        #[arg(long)]
        clearance: Option<f64>,
        /// Override via diameter in mm
        #[arg(long)]
        via: Option<f64>,
        /// Override via drill diameter in mm
        #[arg(long)]
        drill: Option<f64>,
        /// Maximum displacement (mm) of any shoved neighbor track or via
        #[arg(long, default_value_t = 2.0)]
        max_shove_mm: f64,
        /// Maximum number of neighbor nets shoved by one operation
        #[arg(long, default_value_t = 6)]
        max_shoved_nets: usize,
        /// Optional pcb.toml (or folder holding it) for critical nets, per-net widths and drc_allow
        #[arg(long)]
        project: Option<String>,
        /// Allow shoving or dragging locked non-critical copper (critical nets are still refused)
        #[arg(long)]
        unlock: bool,
        /// Write the pcb edit operations JSON to this file and stop: no board is written
        #[arg(long)]
        ops_out: Option<String>,
        /// Plan and check through pcb edit without running DRC or writing a board
        #[arg(long)]
        dry_run: bool,
        #[arg(long, default_value = "pcb_work/shove")]
        work: String,
        /// Output board (default: overwrite the input board)
        #[arg(short, long)]
        out: Option<String>,
    },
    /// Straighten non-octilinear (off-45 degree) tracks into clean 0 / 45 / 90 degree routing via exact
    /// doglegs and local single-layer octilinear A* detours, checked through pcb edit and KiCad DRC.
    Tidy {
        board: String,
        /// Only tidy these nets (comma-separated; default: all unlocked non-critical nets)
        #[arg(long, value_delimiter = ',')]
        net: Vec<String>,
        /// Copper layers to tidy (comma-separated; default: all board copper layers)
        #[arg(long, value_delimiter = ',')]
        layers: Vec<String>,
        /// Minimum off-45 degree segment length to straighten, in mm
        #[arg(long, default_value_t = 0.25)]
        min_length: f64,
        /// Angle tolerance around 0, 45 and 90 degrees treated as octilinear, in degrees
        #[arg(long, default_value_t = 1.0)]
        angle_tol: f64,
        /// Override copper clearance in mm
        #[arg(long)]
        clearance: Option<f64>,
        /// Optional pcb.toml (or folder holding it) for critical nets and drc_allow
        #[arg(long)]
        project: Option<String>,
        /// Allow tidying locked non-critical tracks (critical nets are still skipped or refused)
        #[arg(long)]
        unlock: bool,
        /// Disable local single-layer octilinear A* detour fallback (use analytic 45 degree doglegs only)
        #[arg(long)]
        no_reroute: bool,
        /// Write the pcb edit operations JSON to this file and stop: no board is written
        #[arg(long)]
        ops_out: Option<String>,
        /// Plan and check through pcb edit without running DRC or writing a board
        #[arg(long)]
        dry_run: bool,
        /// Add KiCad 10 teardrop parameters on pads and vias connected to fine traces (<= --teardrop-max-width)
        #[arg(long)]
        teardrops: bool,
        /// Maximum trace width (mm) that receives teardrops when --teardrops is enabled
        #[arg(long, default_value_t = 0.25)]
        teardrop_max_width: f64,
        #[arg(long, default_value = "pcb_work/tidy")]
        work: String,
        /// Output board (default: overwrite the input board)
        #[arg(short, long)]
        out: Option<String>,
    },
    /// The project's state: version against VERSION and TAGS.tsv, gates, decisions, the board, its DRC, and
    /// anything in pcb.toml that is wrong or does not match the board. The first command to run in a session.
    Status {
        /// pcb.toml, or the folder holding it.
        #[arg(long, default_value = ".")]
        project: String,
        /// Skip KiCad DRC (seconds on a large board).
        #[arg(long)]
        no_drc: bool,
        /// Work directory for the DRC report.
        #[arg(long, default_value = "pcb_work/status")]
        work: String,
    },
    /// Find a part in JLCPCB's assembly library: Basic parts first, then Preferred, then Extended, the largest
    /// stock first. Parts Economic assembly does not take are left out. Asks JLCPCB's parts API; nothing is cached
    Search {
        /// What to search for: a value and a description ("100nF X7R"), or a manufacturer's part number
        words: Vec<String>,
        /// Only this package, as JLCPCB names it (0603, SOT-23-5). With no Basic or Preferred part in it, Basic
        /// parts in other packages are listed too
        #[arg(long)]
        package: Option<String>,
        /// List parts that need Standard assembly too
        #[arg(long)]
        standard: bool,
        /// The most parts to list
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// JLCPCB's data for every assembled part (stock, Basic or Extended, Economic), and each part's footprint
    /// matched to JLCPCB's for the CPL's rotation and centre offsets. Reads the parts/ cache beside pcb.toml;
    /// --live fetches it first
    Parts {
        /// pcb.toml, or the folder holding it
        #[arg(long, default_value = ".")]
        project: String,
        /// Fetch every part from EasyEDA and JLCPCB into the cache first, and for a part short on stock, the parts
        /// of its kind and package that have it
        #[arg(long)]
        live: bool,
        #[arg(long, default_value = "pcb_work/parts")]
        work: String,
    },
    /// JLCPCB's symbols for the parts named (every part in the parts/ cache when none is) as one KiCad symbol
    /// library: pins numbered as the footprint's pads and named as `pcb sync` checks them, with the LCSC code and
    /// the footprint set. Draw the schematic with these and `pcb sync` does not refuse its pin names
    Symbol {
        /// LCSC codes, such as C2040
        codes: Vec<String>,
        /// pcb.toml, or the folder holding it
        #[arg(long, default_value = ".")]
        project: String,
        /// Fetch the parts named from EasyEDA and JLCPCB into the cache first
        #[arg(long)]
        live: bool,
        /// The library to write (default: jlc.kicad_sym beside the schematic). Symbols of other parts already in
        /// it are kept
        #[arg(short, long)]
        out: Option<String>,
    },
    /// Bring the board in line with the circuit (project.netlist): add, replace, remove and renet footprints, with
    /// JLCPCB's footprints from the parts cache. Every connected pin must be a pad, named as the part's pin map
    /// names it. Makes the board from [outline] when there is none yet
    Sync {
        /// pcb.toml, or the folder holding it
        #[arg(long, default_value = ".")]
        project: String,
        /// Remove the tracks and vias of nets whose pads change, rather than refusing
        #[arg(long)]
        rip: bool,
        /// Also replace, where it stands, each part whose courtyard is not the one its footprint gives now (a
        /// board made before pcb 0.12.0). Copper is kept; edits to those footprints' silkscreen are lost
        #[arg(long)]
        refit: bool,
        #[arg(long, default_value = "pcb_work/sync")]
        work: String,
        /// Output board (default: the project's board)
        #[arg(short, long)]
        out: Option<String>,
    },
    /// Put parts where pcb.toml [[place]] says (centred frame, mm, y up; KiCad's angle; side), honouring locks,
    /// the assembler's sides, keep-outs and plated pads on the other side. Tracks on a moved part's pads are ripped
    /// and listed; the board goes through the gate
    Place {
        /// pcb.toml, or the folder holding it
        #[arg(long, default_value = ".")]
        project: String,
        /// Only these parts (comma-separated references)
        #[arg(long = "ref", default_value = "")]
        refs: String,
        /// Write nothing: print a [[place]] entry for each part that has none. A part on the board gets the place
        /// it has; a part beside the board gets the free spot nearest the pads it connects to
        #[arg(long)]
        suggest: bool,
        #[arg(long, default_value = "pcb_work/place")]
        work: String,
        /// Output board (default: the project's board)
        #[arg(short, long)]
        out: Option<String>,
    },
    /// Planning drawings in the house style (docs/drawing-standard.md): `placement` writes the top view, the bottom
    /// view and the placement table as A3 SVG sheets, PNG previews and one PDF
    Drawing {
        /// The drawing: placement
        kind: String,
        /// pcb.toml, or the folder holding it
        #[arg(long, default_value = ".")]
        project: String,
        /// PROPOSAL, REVIEWED or RELEASED
        #[arg(long, default_value = "PROPOSAL")]
        status: String,
        /// The drawing's revision (default: the project version)
        #[arg(long)]
        rev: Option<String>,
        /// Folder for the sheets
        #[arg(short, long)]
        out: String,
    },
    /// PNG of the board or a region, nets labelled; with --look, the board as it will look made, in pcb.toml's
    /// [finish] colours (KiCad's raytracer).
    Render {
        board: String,
        /// x0,y0,x1,y1 in mm (KiCad coordinates).
        #[arg(long)]
        region: Option<String>,
        /// Comma-separated nets drawn in red.
        #[arg(long, default_value = "")]
        highlight: String,
        /// Pixels per mm.
        #[arg(long, default_value_t = 40.0)]
        scale: f64,
        #[arg(long)]
        no_labels: bool,
        /// The board as it will look made: mask, silkscreen and copper finish from pcb.toml's [finish].
        #[arg(long)]
        look: bool,
        /// With --look: pcb.toml, or the folder holding it.
        #[arg(long, default_value = ".")]
        project: String,
        /// With --look: top or bottom (the bottom as seen from below).
        #[arg(long, default_value = "top")]
        side: String,
        /// With --look: image width and height in pixels.
        #[arg(long, default_value_t = 2000)]
        width: u32,
        #[arg(long, default_value_t = 2000)]
        height: u32,
        #[arg(long, default_value = "pcb_work/render")]
        work: String,
        #[arg(long, short)]
        out: String,
    },
    /// Pin-centred placement audit, dual-order pre-routing witness, and weighted joint group placement search.
    PlaceAudit {
        board: String,
        /// Target IC reference (default: audit all footprints with more than 4 pads).
        #[arg(long)]
        ic: Option<String>,
        /// Ground net name.
        #[arg(long, default_value = "GND")]
        ground: String,
        /// Escape front corridor length in mm.
        #[arg(long, default_value_t = 2.0)]
        front: f64,
        /// Maximum distance in mm to search for a legal ground via site beside each ground pad.
        #[arg(long, default_value_t = 1.2)]
        via_search: f64,
        /// Override track width in mm.
        #[arg(long)]
        track: Option<f64>,
        /// Override clearance in mm.
        #[arg(long)]
        clear: Option<f64>,
        /// Override via pad diameter in mm.
        #[arg(long)]
        via: Option<f64>,
        /// Override board-edge clearance in mm.
        #[arg(long)]
        edge: Option<f64>,
        /// Ordered RF/filter chain: IC.PIN,PART1,PART2,...,PORT_NET.
        #[arg(long, value_delimiter = ',')]
        chain: Vec<String>,
        /// Track width in mm through the RF chain (required with --chain).
        #[arg(long)]
        rf_track: Option<f64>,
        /// Vendor-mandated pad-to-pin ties: PART:NET=IC.PIN (repeatable).
        #[arg(long = "tie")]
        ties: Vec<String>,
        /// Run dual-order pre-routing witness (F.Cu local MST + 2-layer escapes).
        #[arg(long)]
        route_check: bool,
        /// Nets that must escape to the edge even though they touch a small part.
        #[arg(long, value_delimiter = ',')]
        escape: Vec<String>,
        /// Nets skipped for edge-escape checks.
        #[arg(long, value_delimiter = ',')]
        no_escape: Vec<String>,
        /// Joint group placement specs: REF:PIN[@WEIGHT][+PIN[@WEIGHT]] (repeatable).
        #[arg(long = "group")]
        group: Vec<String>,
        /// Extra parts lifted off the board during --group search.
        #[arg(long, value_delimiter = ',')]
        lift: Vec<String>,
        /// Search radius in mm for --group.
        #[arg(long, default_value_t = 2.0)]
        radius: f64,
        /// Grid step in mm for --group.
        #[arg(long, default_value_t = 0.15)]
        step: f64,
        /// Maximum placement orders tried by --group.
        #[arg(long, default_value_t = 6)]
        max_orders: usize,
        /// Number of top candidates returned by --group.
        #[arg(long, default_value_t = 3)]
        top: usize,
    },
    /// Measure clear channel width along a straight cross-section cut for single tracks, differential pairs or buses.
    Corridor {
        board: String,
        /// Start point "x,y" in mm (KiCad coordinates).
        #[arg(long)]
        from: String,
        /// End point "x,y" in mm (KiCad coordinates).
        #[arg(long)]
        to: String,
        /// Copper layer to probe (e.g. F.Cu, In2.Cu).
        #[arg(long)]
        layer: String,
        /// Target net or comma-separated nets (2 nets = differential pair).
        #[arg(long, value_delimiter = ',')]
        nets: Vec<String>,
        /// Trace width in mm (default: board minimum).
        #[arg(long)]
        width: Option<f64>,
        /// Pair/bus spacing between adjacent nets in mm (default: clearance).
        #[arg(long)]
        gap: Option<f64>,
        /// Outer clearance to flanking obstacles in mm (default: board minimum).
        #[arg(long)]
        clearance: Option<f64>,
    },
    /// Fab capabilities, tiered limits (free/extra/recommended), published JLCPCB stackups with closed-form impedance
    /// widths, KiCad stackup writing, and managed `.kicad_dru` synchronization.
    Fab {
        /// Fab process name (e.g. jlcpcb-4layer-1.6mm). Omit when passing --project.
        #[arg(long)]
        fab: Option<String>,
        /// pcb.toml, or the folder holding it.
        #[arg(long)]
        project: Option<String>,
        /// Fab pricing tier: free or extra.
        #[arg(long, default_value = "free")]
        tier: String,
        /// Target single-ended impedance(s) in ohms (comma-separated, default 50).
        #[arg(long, value_delimiter = ',')]
        z0: Vec<f64>,
        /// Target differential impedance(s) in ohms (comma-separated, default 90,100).
        #[arg(long, value_delimiter = ',')]
        zdiff: Vec<f64>,
        /// Differential pair gap in mm (default: fab gap minimum).
        #[arg(long)]
        diff_gap: Option<f64>,
        /// Pick a specific stackup id (e.g. JLC04161H-3313).
        #[arg(long)]
        stackup: Option<String>,
        /// Write the selected stackup into the project's .kicad_pcb through the DRC gate.
        #[arg(long)]
        write_stackup: bool,
        /// Check managed .kicad_dru conflicts without writing.
        #[arg(long)]
        dru: bool,
        /// Merge the managed fab profile section into <board>.kicad_dru, preserving user rules.
        #[arg(long)]
        write_dru: bool,
        #[arg(long, default_value = "pcb_work/fab")]
        work: String,
    },
    /// Declarative JSON schematic capture: inspect symbol pins (`pins`), verify a plan offline (`check`), or emit a
    /// KiCad 10 `.kicad_sch` with ERC read-back (`build`).
    Sch {
        /// Action: pins, check, or build.
        action: String,
        /// Library path (for pins) or JSON plan path (for check / build).
        input: String,
        /// Filter symbol name (for pins).
        #[arg(long)]
        symbol: Option<String>,
        /// Rotation in degrees (0/90/180/270, for pins).
        #[arg(long, default_value_t = 0)]
        rot: i32,
        /// Extra `.kicad_sym` libraries to load (repeatable).
        #[arg(long = "lib")]
        libs: Vec<String>,
        /// Expected netlist file (`NAME: REF.PIN ...` or JSON map).
        #[arg(long)]
        expect: Option<String>,
        /// Partial plan check (only compare nets for parts drawn so far).
        #[arg(long)]
        partial: bool,
        /// Output `.kicad_sch` path (required for build).
        #[arg(short, long)]
        out: Option<String>,
        /// Skip kicad-cli ERC after build.
        #[arg(long)]
        no_erc: bool,
        #[arg(long, default_value = "pcb_work/sch")]
        work: String,
    },
    /// SPICE simulation harness on stock ngspice + kicad-cli: convergence retry ladder, waveform measures, Tian's
    /// method loop-gain, and parameter sweeps.
    Sim {
        /// Action: run, loopgain, sweep, or measure.
        action: String,
        /// Input `.kicad_sch`, `.cir`/`.spice` deck, or waveform `.dat` file (for measure).
        input: String,
        /// SPICE analysis command (e.g. ".tran 1u 10m" or ".ac dec 50 1 100meg").
        #[arg(long, default_value = ".ac dec 50 1 100meg")]
        analysis: String,
        /// Signals to record (comma-separated, e.g. V(out),I(R1)).
        #[arg(long, value_delimiter = ',')]
        signals: Vec<String>,
        /// Named waveform measures: NAME=KIND SIG [k=v ...] (repeatable).
        #[arg(long = "measure")]
        measures: Vec<String>,
        /// Component value overrides for this run: REF=VAL (repeatable).
        #[arg(long = "set")]
        overrides: Vec<String>,
        /// Break node pair "NODE_X,NODE_Y" for loopgain (Tian's method).
        #[arg(long = "break")]
        break_nodes: Option<String>,
        /// Parameter/component name for sweep (e.g. R1).
        #[arg(long)]
        param: Option<String>,
        /// Comma-separated values for sweep (e.g. 1k,2k,5k,10k).
        #[arg(long, value_delimiter = ',')]
        values: Vec<String>,
        /// Include peak-preserving compacted waveforms up to N points.
        #[arg(long)]
        waves: Option<usize>,
        /// Treat file columns as complex AC (freq re im) for `measure`.
        #[arg(long)]
        ac: bool,
        /// Emit the generated SPICE deck without running ngspice.
        #[arg(long)]
        netlist_only: bool,
        /// ngspice binary path.
        #[arg(long, env = "PCB_NGSPICE", default_value = "ngspice")]
        ngspice: String,
        #[arg(long, default_value = "pcb_work/sim")]
        work: String,
    },
    /// Gate 1 / Gate 2 datasheet-audit evidence packet and judged-finding recorder (requiring datasheet page citations).
    ReviewPacket {
        /// pcb.toml, or the folder holding it.
        #[arg(long, default_value = ".")]
        project: String,
        /// Maximum review-worthy parts to emit (0 = unlimited).
        #[arg(long, default_value_t = 24)]
        limit: usize,
        /// Include two-pin passives as well as ICs, connectors, crystals and 6+ pad parts.
        #[arg(long)]
        all: bool,
        /// Validate and record agent-judged datasheet findings JSON (each finding must cite a datasheet page).
        #[arg(long)]
        record: Option<String>,
        /// Write a Markdown review report to this path.
        #[arg(short, long)]
        out: Option<String>,
        #[arg(long, default_value = "pcb_work/review_packet")]
        work: String,
    },
    /// Signal and power integrity checks: DC IR-drop & Joule heating, routed impedance against stackup, and
    /// same-layer parallel crosstalk.
    Sipi {
        /// pcb.toml, or the folder holding it.
        #[arg(long, default_value = ".")]
        project: String,
    },
    /// 3D mechanical Z-height checks, regional height keepouts, switch/connector edge accessibility, and STEP export.
    Mechanical {
        /// pcb.toml, or the folder holding it.
        #[arg(long, default_value = ".")]
        project: String,
        /// Export a 3D STEP model via `kicad-cli pcb export step` to this path.
        #[arg(long)]
        export_step: Option<String>,
    },
    /// Export a KiCad 10 board to Mentor/Siemens HyperLynx `.hyp` (BoardSim ASCII VERSION=2.11) for external SI/PI tools.
    ExportHyp {
        /// Board file (`.kicad_pcb`).
        board: String,
        /// Output `.hyp` file path.
        #[arg(short, long)]
        out: String,
        /// Optional fab profile name (used for stackup if the board has no embedded `(stackup ...)`).
        #[arg(long)]
        fab: Option<String>,
        /// Optional `pcb.toml` (or folder holding it) to resolve `[project] fab`.
        #[arg(long)]
        project: Option<String>,
    },
}

fn parse_region(s: &str) -> Result<(f64, f64, f64, f64)> {
    let v: Vec<f64> = s.split(',').map(|x| x.trim().parse()).collect::<Result<_, _>>().context("region must be x0,y0,x1,y1")?;
    if v.len() != 4 {
        bail!("region must be x0,y0,x1,y1");
    }
    Ok((v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])))
}

/// What a command hands back: printed through the output contract (src/contract.rs) by `main`.
struct Reply {
    outcome: Outcome,
    /// For an outcome other than done that still carries data (a failed doctor): its code and message.
    error: Option<(String, String)>,
    written: Option<String>,
    warnings: Vec<Warning>,
    human: String,
    data: serde_json::Value,
}

fn emit(_json_mode: bool, ok: bool, human: String, data: serde_json::Value) -> Result<Reply> {
    Ok(Reply { outcome: if ok { Outcome::Done } else { Outcome::Rejected }, error: None, written: None, warnings: vec![], human, data })
}

fn command_name(c: &Cmd) -> &'static str {
    match c {
        Cmd::Roundtrip { .. } => "roundtrip",
        Cmd::Info { .. } => "info",
        Cmd::ImportTscircuit { .. } => "import-tscircuit",
        Cmd::Route { .. } => "route",
        Cmd::Render { .. } => "render",
        Cmd::Doctor { .. } => "doctor",
        Cmd::Init { .. } => "init",
        Cmd::New { .. } => "new",
        Cmd::Edit { .. } => "edit",
        Cmd::Diff { .. } => "diff",
        Cmd::Status { .. } => "status",
        Cmd::Quality { .. } => "quality",
        Cmd::Length { .. } => "length",
        Cmd::Tune { .. } => "tune",
        Cmd::Bottleneck { .. } => "bottleneck",
        Cmd::Shove { .. } => "shove",
        Cmd::Tidy { .. } => "tidy",
        Cmd::Zone { .. } => "zone",
        Cmd::CompareGerbers { .. } => "compare-gerbers",
        Cmd::Art { .. } => "art",
        Cmd::Paste { .. } => "paste",
        Cmd::Release { .. } => "release",
        Cmd::Check { .. } => "check",
        Cmd::Gate { .. } => "gate",
        Cmd::Parts { .. } => "parts",
        Cmd::Search { .. } => "search",
        Cmd::Symbol { .. } => "symbol",
        Cmd::Sync { .. } => "sync",
        Cmd::Place { .. } => "place",
        Cmd::Drawing { .. } => "drawing",
        Cmd::PlaceAudit { .. } => "place-audit",
        Cmd::Corridor { .. } => "corridor",
        Cmd::Fab { .. } => "fab",
        Cmd::Sch { .. } => "sch",
        Cmd::Sim { .. } => "sim",
        Cmd::ReviewPacket { .. } => "review-packet",
        Cmd::Sipi { .. } => "sipi",
        Cmd::Mechanical { .. } => "mechanical",
        Cmd::ExportHyp { .. } => "export-hyp",
    }
}

/// Print to stdout; a closed stdout (piped into `head`) is not an error worth a panic, which would abort inside the
/// panic hook (review 6, K10). The exit code still says what happened.
fn out(text: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stdout(), "{text}");
}

fn main() {
    // a usage error keeps the contract too when --json was asked for
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            use clap::error::ErrorKind;
            if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) || !std::env::args().any(|a| a == "--json") {
                e.exit();
            }
            let msg = e.to_string();
            let v = contract::envelope("usage", Outcome::Refused, None, &[], Some(("usage", msg.trim())), json!({}));
            out(&serde_json::to_string_pretty(&v).unwrap_or_default());
            std::process::exit(Outcome::Refused.exit_code());
        }
    };
    let json_mode = cli.json;
    let name = command_name(&cli.cmd);
    // a panic keeps the contract too: one envelope, outcome failed, exit 3 (review 5, 10)
    {
        std::panic::set_hook(Box::new(move |info| {
            let msg = format!("pcb panicked: {info}");
            if json_mode {
                let v = contract::envelope(name, Outcome::Failed, None, &[], Some(("panic", &msg)), json!({}));
                out(&serde_json::to_string_pretty(&v).unwrap_or_default());
            } else {
                eprintln!("failed [panic]: {msg}");
            }
            std::process::exit(Outcome::Failed.exit_code());
        }));
    }
    let (outcome, value, human) = match run(cli) {
        Ok(r) => {
            let v = contract::envelope(name, r.outcome, r.written.as_deref(), &r.warnings, r.error.as_ref().map(|(c, m)| (c.as_str(), m.as_str())), r.data);
            let mut h = r.human;
            for w in &r.warnings {
                h += &format!("\nwarning [{}]: {}", w.code, w.message);
            }
            (r.outcome, v, h)
        }
        Err(e) => {
            let (outcome, code) = contract::classify(&e);
            let msg = format!("{e:#}");
            let v = contract::envelope(name, outcome, None, &[], Some((&code, &msg)), json!({}));
            (outcome, v, format!("{} [{code}]: {msg}", outcome.name()))
        }
    };
    if json_mode {
        out(&serde_json::to_string_pretty(&value).unwrap_or_default());
    } else if outcome == Outcome::Done {
        out(&human);
    } else {
        eprintln!("{human}");
    }
    std::process::exit(outcome.exit_code());
}

/// The project's [[length]] groups, or the one named.
fn length_groups<'a>(p: &'a project::Project, group: Option<&str>) -> Result<Vec<&'a length::Group>> {
    if p.length.is_empty() {
        return Err(contract::refused("config", "pcb.toml has no [[length]] groups"));
    }
    let gs: Vec<&length::Group> = p.length.iter().filter(|g| group.is_none_or(|n| g.name == n)).collect();
    if gs.is_empty() {
        return Err(contract::refused("usage", format!("no [[length]] group {:?}; pcb.toml has {}", group.unwrap_or(""), p.length.iter().map(|g| g.name.as_str()).collect::<Vec<_>>().join(", "))));
    }
    Ok(gs)
}

/// Warnings for a board's stackup and a group's names: what the lengths rest on.
fn length_warnings(b: &Board, gs: &[&length::Group]) -> Vec<Warning> {
    let mut w = vec![];
    if !length::stack(b).from_stackup {
        w.push(contract::warn("stackup-missing", length::STACKUP_MISSING));
    }
    for g in gs {
        let (_, none) = length::expand(b, &g.nets);
        if !none.is_empty() {
            w.push(contract::warn("length-unmatched", format!("[[length]] {}: {} match no net on the board", g.name, none.join(", "))));
        }
    }
    w
}

fn length_report(proj: &str, group: Option<&str>) -> Result<Reply> {
    let l = project::load(&project::locate(proj))?;
    let problems = project::check(&l.project);
    if !problems.is_empty() {
        return Err(contract::refused("config", format!("{} problem(s) in {}: {}", problems.len(), l.path.display(), problems.join("; "))));
    }
    let b = board::Board::load(&l.board_path().to_string_lossy())?;
    let gs = length_groups(&l.project, group)?;
    let st = length::stack(&b);
    let reports: Vec<length::GroupReport> = gs.iter().map(|g| length::judge(&b, &st, g)).collect();
    let mut h = String::new();
    for r in &reports {
        let lim = match (&r.reference, r.max_delta_mm, r.window_mm) {
            (Some(x), Some(d), _) => format!("±{d} mm of {x}{}", r.reference_mm.map(|m| format!(" ({m} mm)")).unwrap_or_default()),
            (None, Some(d), _) => format!("within {d} mm of each other"),
            (_, None, Some((lo, hi))) => format!("{lo} to {hi} mm"),
            _ => "no limit".into(),
        };
        h += &format!("{}: {} members, {} failing; limit {lim}{}\n", r.name, r.members.len(), r.failing, r.worst_mm.map(|w| format!("; worst {w} mm ({})", r.worst.clone().unwrap_or_default())).unwrap_or_default());
        for m in &r.members {
            let len = m.mm.map(|x| format!("{x:>8.3} mm  {:>7.3} planar + {:.3} in {} via(s)", m.planar_mm, m.barrel_mm, m.vias)).unwrap_or_else(|| "      no length".into());
            let d = m.delta_mm.map(|d| format!("  Δ {d:+.3}")).unwrap_or_default();
            let stub = if m.stub_mm > 0.05 { format!("  {} mm off the path", m.stub_mm) } else { String::new() };
            h += &format!("  {} {:<12} {len}{d}{stub}{}\n", if m.problems.is_empty() { "ok  " } else { "FAIL" }, m.member, if m.problems.is_empty() { String::new() } else { format!("  ({})", m.problems.join("; ")) });
        }
    }
    let failing: usize = reports.iter().map(|r| r.failing).sum();
    let warnings = length_warnings(&b, &gs);
    let data = json!({ "groups": reports, "failing": failing, "stackup": { "layers": st.layers, "z_mm": st.z.iter().map(|z| length::r3(*z * 10.0) / 10.0).collect::<Vec<_>>(), "from_stackup": st.from_stackup } });
    Ok(Reply { outcome: if failing == 0 { Outcome::Done } else { Outcome::Rejected }, error: None, written: None, warnings, human: h.trim_end().to_string(), data })
}

fn tune_cmd(proj: &str, group: Option<&str>, nets: &[String], unlock: bool, ops_out: Option<&str>, work: &str, out: Option<&str>) -> Result<Reply> {
    let l = project::load(&project::locate(proj))?;
    let problems = project::check(&l.project);
    if !problems.is_empty() {
        return Err(contract::refused("config", format!("{} problem(s) in {}: {}", problems.len(), l.path.display(), problems.join("; "))));
    }
    let gs = length_groups(&l.project, group)?;
    let out = out.map(String::from).unwrap_or_else(|| l.board_path().to_string_lossy().to_string());
    let b = board::Board::load(&l.board_path().to_string_lossy())?;
    let mut warnings = length_warnings(&b, &gs);
    let r = tune::run(&l, &gs, &tune::Opts { nets, unlock }, ops_out, &out, std::path::Path::new(work))?;
    let mut h = String::new();
    for m in &r.members {
        h += &format!("  {} {} {}: {} -> {} mm (window {} to {}){}\n", if m.ok { "ok  " } else { "LEFT" }, m.group, m.member, m.before_mm.map(|x| x.to_string()).unwrap_or("-".into()), m.after_mm.map(|x| x.to_string()).unwrap_or("-".into()), m.window_mm.0, m.window_mm.1, if m.done.is_empty() { "; nothing found that fits".to_string() } else { format!("; {}", m.done.join("; ")) });
    }
    for s in &r.skipped {
        h += &format!("  skipped {s}\n");
    }
    // a member left outside its window is a rejected result, as `pcb length` would call the board (review 30, 6):
    // the gate writes it to the `.rejected` name and the board is untouched
    let rejected = !r.regressions.is_empty() || !r.outside.is_empty();
    match (&r.written, ops_out) {
        (None, _) => h += &format!("{} of {} members still outside their window, nothing to change", r.outside.len(), r.members.len()),
        // the file is written even when the outcome is rejected: it holds what was found, the board is untouched
        // either way, and the outcome says the set is partial (review 31, 4)
        (Some(f), Some(_)) => h += &format!("{} operations written to {f}; no board written{}", r.ops.len(), if r.outside.is_empty() { String::new() } else { format!("; {} of {} members still outside their window, so the operations are partial", r.outside.len(), r.members.len()) }),
        (Some(f), None) => {
            h += &format!("{} operations; DRC {} -> {}; wrote {f}", r.ops.len(), r.drc_total_before, r.drc_total_after);
            for g in &r.regressions {
                h += &format!("\n  worse: {g}");
            }
        }
    }
    if !r.outside.is_empty() {
        warnings.push(contract::warn("tune-incomplete", format!("still outside the window: {}", r.outside.join(", "))));
    }
    if !unlock && b.tracks.iter().any(|t| t.locked && gs.iter().any(|g| length::members(&b, g).contains(&t.net))) {
        warnings.push(contract::warn("tune-locked", "some members' tracks are locked and were left as they are; --unlock lets pcb tune change them (what replaces them is locked)"));
    }
    warnings.extend(r.allowed.iter().map(|a| contract::warn("drc-allowed", format!("{a} (within pcb.toml drc_allow)"))));
    let written = if ops_out.is_some() { None } else { r.written.clone() };
    Ok(Reply { outcome: if rejected { Outcome::Rejected } else { Outcome::Done }, error: None, written, warnings, human: h.trim_end().to_string(), data: serde_json::to_value(&r)? })
}

fn run(cli: Cli) -> Result<Reply> {
    match cli.cmd {
        Cmd::Roundtrip { board } => {
            let src = std::fs::read_to_string(&board)?;
            let b = Board::from_str(src.clone())?;
            let out = sexpr::Edits::default().apply(&b.src)?;
            let same = out == src;
            emit(cli.json, same, format!("{board}: {} bytes, round trip {}", src.len(), if same { "identical" } else { "DIFFERENT" }), json!({ "bytes": src.len(), "identical": same }))
        }
        Cmd::Info { board, reference, net } => {
            let b = Board::load(&board)?;
            if let Some(r) = reference {
                let f = b.footprint_by_ref(&r).with_context(|| format!("no footprint {r}"))?;
                let mut h = format!("{} {} ({}) at {:.3},{:.3} rot {} {}{}\n", f.reference, f.value, f.lib_id, f.x, f.y, f.rot, f.layer, if f.locked { " locked" } else { "" });
                for p in &f.pads {
                    h += &format!("  pad {:>4} {:<12} at {:.3},{:.3} {}x{} {}\n", p.number, p.net, p.x, p.y, p.w, p.h, p.kind);
                }
                return emit(cli.json, true, h, serde_json::to_value(f)?);
            }
            if let Some(n) = net {
                // a net the board does not have is the caller's mistake (review 12, R7)
                if !b.nets.contains(&n) {
                    return Err(contract::refused("unknown-net", format!("no net {n} on this board")));
                }
                let pads: Vec<_> = b.footprints.iter().flat_map(|f| f.pads.iter().filter(|p| p.net == n).map(move |p| json!({ "pad": format!("{}.{}", f.reference, p.number), "x": p.x, "y": p.y }))).collect();
                let tracks: Vec<_> = b.tracks.iter().filter(|t| t.net == n).collect();
                let vias: Vec<_> = b.vias.iter().filter(|v| v.net == n).collect();
                let len: f64 = tracks.iter().map(|t| ((t.x1 - t.x0).powi(2) + (t.y1 - t.y0).powi(2)).sqrt()).sum::<f64>() + 0.0;
                let h = format!("{n}: {} pads, {} track segments ({len:.1} mm), {} vias", pads.len(), tracks.len(), vias.len());
                return emit(cli.json, true, h, json!({ "net": n, "pads": pads, "tracks": tracks, "vias": vias, "track_length_mm": len }));
            }
            let (x0, y0, x1, y1) = b.bbox();
            let locked = b.tracks.iter().filter(|t| t.locked).count();
            let h = format!(
                "{board}: {:.1} x {:.1} mm, {} copper layers, {} footprints, {} nets, {} tracks ({} locked), {} vias, {} zones",
                x1 - x0, y1 - y0, b.copper_layers.len(), b.footprints.len(), b.nets.len(), b.tracks.len(), locked, b.vias.len(), b.zones.len()
            );
            emit(cli.json, true, h, json!({
                "size_mm": [x1 - x0, y1 - y0], "origin": [x0, y0], "copper_layers": b.copper_layers,
                "footprints": b.footprints.len(), "nets": b.nets.len(), "tracks": b.tracks.len(),
                "locked_tracks": locked, "vias": b.vias.len(), "zones": b.zones.len()
            }))
        }
        Cmd::ImportTscircuit { circuit_json, layers, allow_cross_net, out } => {
            let src = std::fs::read_to_string(&circuit_json)?;
            let (text, st) = import_tscircuit::convert(&src, layers, &allow_cross_net.split(',').filter(|x| !x.is_empty()).map(String::from).collect::<Vec<_>>())?;
            std::fs::write(&out, &text)?;
            // the project file carries the design rules; written only if none exists, so hand-tuned rules survive
            let pro = std::path::Path::new(&out).with_extension("kicad_pro");
            if !pro.exists() {
                let stem = pro.file_stem().and_then(|s| s.to_str()).unwrap_or("board");
                std::fs::write(&pro, import_tscircuit::project_file(stem))?;
            }
            Ok(Reply {
                outcome: Outcome::Done,
                error: None,
                written: Some(out.clone()),
                warnings: st.warnings.clone(),
                human: format!("wrote {out}: {} footprints, {} pads, {} nets, {} segments, {} vias", st.footprints, st.pads, st.nets, st.segments, st.vias),
                data: json!({ "footprints": st.footprints, "pads": st.pads, "nets": st.nets, "segments": st.segments, "vias": st.vias, "origin_margin_mm": import_tscircuit::MARGIN }),
            })
        }
        Cmd::Route { board, region, nets, passes, freerouting, java, work, rip, layers, timeout, width, prewire, no_zones, attempts, project: proj, staged, max_cross_mm, out } => {
            let prewire = match &prewire {
                Some(p) if !std::path::Path::new(p).is_file() => return Err(contract::refused("usage", format!("--prewire {p}: no such file"))),
                Some(p) => edit::parse_ops(&std::fs::read_to_string(p).map_err(|e| contract::failed("io", format!("reading {p}: {e}")))?)?,
                None => vec![],
            };
            let mut widths = std::collections::BTreeMap::new();
            for w in &width {
                let (n, mm) = w.split_once('=').ok_or_else(|| contract::refused("usage", format!("--width {w}: use NET=MM")))?;
                let mm: f64 = mm.parse().ok().filter(|v: &f64| *v > 0.0 && *v <= 25.0).ok_or_else(|| contract::refused("usage", format!("--width {w}: MM must be a number above 0 and at most 25")))?;
                if widths.insert(n.to_string(), mm).is_some() {
                    return Err(contract::refused("usage", format!("--width names {n} twice")));
                }
            }
            let proj_nets = match &proj {
                Some(pp) => project::load(&project::locate(pp))?.project.nets,
                None => Default::default(),
            };
            let layer_list: Vec<String> = layers.split(',').filter(|s| !s.is_empty()).map(String::from).collect();
            let o = route::Opts {
                region: parse_region(&region)?,
                nets: nets.split(',').filter(|s| !s.is_empty()).map(String::from).collect(),
                passes,
                fr_jar: std::fs::canonicalize(&freerouting).with_context(|| format!("Freerouting jar {freerouting}"))?,
                java: std::path::PathBuf::from(&java),
                work: std::path::PathBuf::from(&work),
                rip: match rip.as_str() {
                    "none" | "" => route::Rip::None,
                    "all" => route::Rip::All,
                    l => route::Rip::Nets(l.split(',').filter(|s| !s.is_empty()).map(String::from).collect()),
                },
                layers: layers.split(',').filter(|s| !s.is_empty()).map(String::from).collect(),
                timeout_s: timeout,
                widths,
                prewire,
                no_zones,
                attempts,
                critical: proj_nets.iter().filter(|(_, r)| r.class.as_deref() == Some("critical")).map(|(n, _)| n.clone()).collect(),
                rule_widths: proj_nets.iter().filter(|(_, r)| r.class.as_deref() != Some("critical")).filter_map(|(n, r)| Some((n.clone(), r.width_mm?))).collect(),
                // the widest the current asks on a layer the router may use, to 0.01 mm up
                current_widths: proj_nets
                    .iter()
                    .filter(|(_, r)| r.class.as_deref() != Some("critical") && r.width_mm.is_none())
                    .filter_map(|(n, r)| {
                        let a = r.current_a?;
                        let w = layer_list.iter().map(|l| check::ipc_width_mm(a, l == "F.Cu" || l == "B.Cu")).fold(0.0, f64::max);
                        Some((n.clone(), (w * 100.0).ceil() / 100.0))
                    })
                    .collect(),
            };
            let out = out.unwrap_or_else(|| board.clone());
            if max_cross_mm.is_some() && !staged {
                return Err(contract::refused("usage", "--max-cross-mm goes with --staged"));
            }
            let mut stage_note = String::new();
            let mut cross: Vec<String> = vec![];
            let rep = if staged {
                if o.layers.len() < 2 {
                    return Err(contract::refused("usage", "--staged needs two or more --layers: the first is routed alone, then the rest are opened"));
                }
                // a rejected stage 2 puts the output back as it was before stage 1 wrote it
                let orig = std::fs::read(&out).ok();
                // stage 1: the first layer alone
                let first = route::Opts { layers: vec![o.layers[0].clone()], work: o.work.join("stage1"), ..o.clone() };
                let r1 = route::run(&board, &out, &first)?;
                if !r1.regressions.is_empty() || r1.still_open.is_empty() {
                    stage_note = format!("\nstaged: {} alone {}", o.layers[0], if r1.regressions.is_empty() { "connected every net" } else { "was rejected" });
                    r1
                } else {
                    // stage 2: every layer, for the nets the first left open; the prewire is in the board already
                    let before = board::Board::load(&out)?;
                    // a --width for a net stage 1 closed is not stage 2's (review 22, 7: it was refused as a net the run does not route)
                    let second = route::Opts { nets: r1.still_open.clone(), rip: route::Rip::None, prewire: vec![], work: o.work.join("stage2"), widths: o.widths.iter().filter(|(n, _)| r1.still_open.contains(n)).map(|(n, w)| (n.clone(), *w)).collect(), ..o.clone() };
                    let mut r2 = route::run(&out, &out, &second)?;
                    stage_note = format!("\nstaged: {} alone left {:?} open; stage 2 on {:?} added {} segments and {} vias", o.layers[0], r1.still_open, o.layers, r2.added_segments, r2.added_vias);
                    // the report is the two stages' together: nets stage 1 dropped stay dropped, its vias on pads
                    // stay warned of
                    r2.after_stage(&r1);
                    // what stage 2 laid off the first layer, per net: the longest connected run
                    if r2.regressions.is_empty() {
                        let after = board::Board::load(&r2.written)?;
                        let key = |t: &board::Track| ((t.x0 * 1e4).round() as i64, (t.y0 * 1e4).round() as i64, (t.x1 * 1e4).round() as i64, (t.y1 * 1e4).round() as i64, t.layer.clone());
                        let had: std::collections::BTreeSet<_> = before.tracks.iter().map(key).collect();
                        // a track that was there, cut where new copper joins its middle, is still that track: a
                        // piece lying along a track of its net and layer is not new (review 21, 11)
                        let new: Vec<&board::Track> = after.tracks.iter().filter(|t| t.layer != o.layers[0] && !had.contains(&key(t)) && !route::piece_of_existing(t, &before.tracks)).collect();
                        let mut runs: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
                        // segments of one net and layer that share an end form a run
                        let mut group: Vec<usize> = (0..new.len()).collect();
                        fn root(g: &mut [usize], mut i: usize) -> usize {
                            while g[i] != i {
                                g[i] = g[g[i]];
                                i = g[i];
                            }
                            i
                        }
                        let near = |a: (f64, f64), c: (f64, f64)| (a.0 - c.0).hypot(a.1 - c.1) < 1e-3;
                        for i in 0..new.len() {
                            for j in i + 1..new.len() {
                                let (a, c) = (new[i], new[j]);
                                if a.net == c.net && a.layer == c.layer && (near((a.x0, a.y0), (c.x0, c.y0)) || near((a.x0, a.y0), (c.x1, c.y1)) || near((a.x1, a.y1), (c.x0, c.y0)) || near((a.x1, a.y1), (c.x1, c.y1))) {
                                    let (ri, rj) = (root(&mut group, i), root(&mut group, j));
                                    group[ri] = rj;
                                }
                            }
                        }
                        let mut len: std::collections::BTreeMap<usize, f64> = std::collections::BTreeMap::new();
                        for (i, t) in new.iter().enumerate() {
                            let r = root(&mut group, i);
                            *len.entry(r).or_default() += (t.x1 - t.x0).hypot(t.y1 - t.y0);
                        }
                        for (r, l) in len {
                            let e = runs.entry(new[r].net.clone()).or_default();
                            *e = e.max(l);
                        }
                        cross = runs.iter().map(|(n, l)| format!("{n} {l:.1} mm")).collect();
                        r2.cross_runs_mm = runs.iter().map(|(n, l)| (n.clone(), (l * 1e3).round() / 1e3)).collect();
                        if let Some(cap) = max_cross_mm {
                            let over: Vec<String> = runs.iter().filter(|(_, l)| **l > cap + 1e-6).map(|(n, l)| format!("crossing {n}: {l:.1} mm off {}, over {cap} mm", o.layers[0])).collect();
                            if !over.is_empty() {
                                // the result stands aside like any rejected write
                                let rej = std::path::Path::new(&out).with_extension("rejected.kicad_pcb");
                                std::fs::rename(&r2.written, &rej).map_err(|e| contract::failed("io", format!("moving the result aside: {e}")))?;
                                r2.written = rej.to_string_lossy().to_string();
                                r2.regressions = over;
                            }
                        }
                    }
                    if !r2.regressions.is_empty() {
                        match &orig {
                            Some(bytes) => std::fs::write(&out, bytes).map_err(|e| contract::failed("io", format!("restoring {out}: {e}")))?,
                            None => {
                                let _ = std::fs::remove_file(&out);
                                for ext in ["kicad_pro", "kicad_prl", "kicad_dru"] {
                                    let _ = std::fs::remove_file(std::path::Path::new(&out).with_extension(ext));
                                }
                            }
                        }
                    }
                    r2
                }
            } else {
                route::run(&board, &out, &o)?
            };
            let h = format!(
                "wrote {} in {:.0} s: removed {} segments and {} vias inside the region, added {} segments and {} vias {:?}; dropped {} outside, {} other nets, {} duplicates\nstill open: {:?}\nDRC {} -> {}\nfixed:\n  {}\nregressions:\n  {}",
                rep.written, rep.seconds, rep.ripped_segments, rep.ripped_vias, rep.added_segments, rep.added_vias, rep.nets_routed, rep.dropped_outside, rep.dropped_other_nets, rep.dropped_duplicates,
                rep.still_open, rep.drc_total_before, rep.drc_total_after, rep.fixed.join("\n  "), rep.regressions.join("\n  ")
            ) + &stage_note + &if cross.is_empty() { String::new() } else { format!("\nlongest run off the first layer: {}", cross.join(", ")) };
            let mut warnings: Vec<Warning> = rep.still_open.iter().map(|n| contract::warn("still-open", format!("{n} is still not fully connected"))).collect();
            // an open net laid wider than a pad it has to enter: a likely reason, named (0.12.1; rp2040-dev's 1.1 V
            // and 3.3 V nets at 0.3 mm into the RP2040's 0.2 mm pads were left open with only still-open to say so).
            // A net with no width of its own was laid at the board's default (review 29, 4)
            if !rep.still_open.is_empty() && let Ok(after) = board::Board::load(&rep.written) {
                let default = std::fs::read_to_string(std::path::Path::new(&board).with_extension("kicad_pro")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v.pointer("/net_settings/classes/0/track_width").and_then(|x| x.as_f64())).filter(|w| *w > 0.0);
                let mut laid = rep.net_widths.clone();
                if let Some(w) = default {
                    for n in &rep.still_open {
                        laid.entry(n.clone()).or_insert(w);
                    }
                }
                for (n, pad, across, w) in route::wider_than_pads(&after, &rep.still_open, &laid) {
                    warnings.push(contract::warn("width-over-pad", format!("{n} is open and its width, {w} mm, is wider than {pad} ({across} mm across): the router cannot bring a track that wide into the pad between its neighbours, and does not narrow one, so this is a likely reason. Try the pad's width (--width {n}={across} or [nets.{n:?}] width_mm) and widen the track by hand where there is room; if the net stays open at that width the cause is room, not width: lay it by hand with pcb edit")));
                }
            }
            warnings.extend(rep.declared_pinless_nets.iter().map(|n| contract::warn("pinless-net", format!("{n} has copper but no pads; declared to Freerouting"))));
            if let Some(e) = &rep.attempt_error {
                warnings.push(contract::warn("second-run-failed", format!("the router's second run, without region keep-outs, gave no result; pcb kept the first run's result: {e}")));
            }
            for n in &rep.plane_open {
                warnings.push(contract::warn("plane-open", format!("{n} has a zone and pads its fills do not join; the router lays nothing for a zone's net. Run pcb zone (with a [[stitch]] for it), or name it in --nets to route it as tracks")));
            }
            if !rep.dropped_nets.is_empty() {
                warnings.push(contract::warn("route-partial", format!("the result was worse only where {} ran, so their new copper was dropped and the rest kept; route them again, or lay them with pcb edit", rep.dropped_nets.join(", "))));
            }
            if !rep.plane_split.is_empty() {
                warnings.push(contract::warn("plane-split", format!("the new tracks cut zone fills apart ({}); run pcb zone again, with stitching vias for the net", rep.plane_split.join("; "))));
            }
            if !rep.vias_in_pads.is_empty() {
                warnings.push(contract::warn("via-in-pad", format!("the router laid vias on pasted pads ({}); pcb check reports each. Move them off with pcb edit, or route again with the pad's net pre-wired away from the pad", rep.vias_in_pads.join(", "))));
            }
            if rep.joins_outside_region > 0 {
                warnings.push(contract::warn("join-outside-region", format!("{} joins in the middle of tracks wholly outside the region were left unsplit", rep.joins_outside_region)));
            }
            Ok(Reply {
                outcome: if rep.regressions.is_empty() { Outcome::Done } else { Outcome::Rejected },
                error: None,
                written: Some(rep.written.clone()),
                warnings,
                human: h,
                data: serde_json::to_value(&rep)?,
            })
        }
        Cmd::Doctor { freerouting, java, work } => {
            let (checks, warnings) = doctor::run(std::path::Path::new(&work), freerouting.as_deref().map(std::path::Path::new), &java)?;
            let bad: Vec<&doctor::Check> = checks.iter().filter(|c| !c.ok).collect();
            let human = checks.iter().map(|c| format!("{} {}: {}{}", if c.ok { "ok  " } else { "FAIL" }, c.name, c.found, if c.ok { String::new() } else { format!(" (want {})", c.want) })).collect::<Vec<_>>().join("\n");
            // the checks travel with a failure too (review 5, 12)
            let error = (!bad.is_empty()).then(|| ("tools-mismatch".to_string(), format!("{} of {} tool checks failed", bad.len(), checks.len())));
            Ok(Reply { outcome: if bad.is_empty() { Outcome::Done } else { Outcome::Refused }, error, written: None, warnings, human, data: json!({ "checks": checks }) })
        }
        Cmd::Init { board, name, out } => {
            let b = Board::load(&board)?;
            let bp = std::path::Path::new(&board);
            let out = out.map(std::path::PathBuf::from).unwrap_or_else(|| bp.with_file_name("pcb.toml"));
            if out.exists() {
                return Err(contract::refused("exists", format!("{} exists; pcb init does not overwrite a project file", out.display())));
            }
            let name = name.unwrap_or_else(|| bp.file_stem().and_then(|s| s.to_str()).unwrap_or("board").to_string());
            let rel = relative(bp, out.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new(".")));
            let text = project::init_text(&name, &rel, &b);
            // what init writes must read back cleanly, or it is pcb's bug
            let p = project::parse(&text).map_err(|e| anyhow::anyhow!("pcb init wrote a file it cannot read: {e}"))?;
            // and must pass the checks status runs, or status would refuse it at once (review 8, 10)
            let problems = project::check(&p);
            if !problems.is_empty() {
                return Err(contract::refused("config", format!("the file init would write has problems: {}", problems.join("; "))));
            }
            std::fs::write(&out, &text).map_err(|e| contract::failed("io", format!("writing {}: {e}", out.display())))?;
            // the board must be found from the written file, as status will look for it (review 8, 8)
            let back = project::load(&out)?;
            if !back.board_path().exists() {
                let _ = std::fs::remove_file(&out);
                return Err(anyhow::anyhow!("pcb init wrote board = {rel:?}, which does not lead from {} to {board}", out.display()));
            }
            let o = out.display().to_string();
            Ok(Reply {
                outcome: Outcome::Done,
                error: None,
                written: Some(o.clone()),
                warnings: vec![],
                human: format!("wrote {o}: {name}, {} layers, {} net rules", p.project.layers, p.nets.len()),
                data: json!({ "name": name, "board": rel, "layers": p.project.layers, "fab": p.project.fab, "nets": p.nets.keys().collect::<Vec<_>>() }),
            })
        }
        Cmd::New { name, dir, layers, size, mask } => {
            let dir = std::path::PathBuf::from(dir.unwrap_or_else(|| name.clone()));
            let size_mm = size.split_once(['x', 'X']).and_then(|(w, h)| Some([w.trim().parse::<f64>().ok()?, h.trim().parse::<f64>().ok()?])).ok_or_else(|| contract::refused("config", format!("size {size:?}: WxH in mm, for example 60x40")))?;
            let files = scaffold::run(&scaffold::Opts { name: &name, dir: &dir, layers, size_mm, mask: &mask })?;
            let d = dir.display().to_string();
            Ok(Reply {
                outcome: Outcome::Done,
                error: None,
                written: Some(d.clone()),
                warnings: vec![],
                human: format!("wrote {d}: {name}, {layers} layers, {} files. Next: git init, draw hw/{name}.kicad_sch, pcb parts --live, pcb sync", files.len()),
                data: json!({ "name": name, "dir": d, "layers": layers, "pcb": scaffold::pin(), "files": files }),
            })
        }
        Cmd::Status { project: proj, no_drc, work } => status(&proj, no_drc, &work),
        Cmd::Length { project: proj, group } => length_report(&proj, group.as_deref()),
        Cmd::Tune { project: proj, group, nets, unlock, ops_out, work, out } => tune_cmd(&proj, group.as_deref(), &nets, unlock, ops_out.as_deref(), &work, out.as_deref()),
        Cmd::Bottleneck { board, net, layers, width, clearance, via, drill, max_shove_mm, project: proj, unlock } => {
            bottleneck_cmd(&board, &net, &layers, width, clearance, via, drill, max_shove_mm, proj.as_deref(), unlock)
        }
        Cmd::Shove {
            board,
            net,
            all,
            waypoints,
            drag_track,
            drag_via,
            to,
            open_gap,
            layer,
            gap,
            axis,
            layers,
            width,
            min_width,
            clearance,
            via,
            drill,
            max_shove_mm,
            max_shoved_nets,
            project: proj,
            unlock,
            ops_out,
            dry_run,
            work,
            out,
        } => shove_cmd(
            &board,
            &net,
            all,
            waypoints.as_deref(),
            drag_track.as_deref(),
            drag_via.as_deref(),
            to.as_deref(),
            open_gap.as_deref(),
            layer.as_deref(),
            gap,
            &axis,
            &layers,
            width,
            min_width,
            clearance,
            via,
            drill,
            max_shove_mm,
            max_shoved_nets,
            proj.as_deref(),
            unlock,
            ops_out.as_deref(),
            dry_run,
            &work,
            out.as_deref(),
        ),
        Cmd::Tidy {
            board,
            net,
            layers,
            min_length,
            angle_tol,
            clearance,
            project: proj,
            unlock,
            no_reroute,
            ops_out,
            dry_run,
            teardrops,
            teardrop_max_width,
            work,
            out,
        } => tidy_cmd(
            &board,
            &net,
            &layers,
            min_length,
            angle_tol,
            clearance,
            proj.as_deref(),
            unlock,
            !no_reroute,
            ops_out.as_deref(),
            dry_run,
            teardrops,
            teardrop_max_width,
            &work,
            out.as_deref(),
        ),
        Cmd::Quality { project: proj, top } => {
            let l = project::load(&project::locate(&proj))?;
            let b = board::Board::load(&l.board_path().to_string_lossy())?;
            let r = quality::run(&b, &l.project);
            let mut h = format!("{} mm of track on {} nets, {} vias\n", r.total_track_mm, r.nets.len(), r.vias);
            let mut list = |title: &str, rows: Vec<String>| {
                if !rows.is_empty() {
                    h += &format!("{title}\n  {}\n", rows.into_iter().take(top).collect::<Vec<_>>().join("\n  "));
                }
            };
            let mut d: Vec<&quality::NetStats> = r.nets.iter().filter(|n| n.detour.is_some()).collect();
            d.sort_by(|a, c| c.detour.unwrap().total_cmp(&a.detour.unwrap()));
            list("longest detours (routed length over shortest path):", d.iter().filter(|n| n.detour.unwrap() > 1.2).map(|n| format!("{} {}x: {} mm for {} mm", n.net, n.detour.unwrap(), n.length_mm, n.tree_mm)).collect());
            let mut v: Vec<&quality::NetStats> = r.nets.iter().filter(|n| n.pads == 2 && n.vias > 2).collect();
            v.sort_by_key(|n| std::cmp::Reverse(n.vias));
            list("two-pad nets with more than 2 vias:", v.iter().map(|n| format!("{} {} vias", n.net, n.vias)).collect());
            let mut sg: Vec<&quality::NetStats> = r.nets.iter().filter(|n| n.segments_per_10mm.is_some_and(|x| x > 6.0)).collect();
            sg.sort_by(|a, c| c.segments_per_10mm.unwrap().total_cmp(&a.segments_per_10mm.unwrap()));
            list("routes in slivers (segments per 10 mm):", sg.iter().map(|n| format!("{} {}: {} segments in {} mm", n.net, n.segments_per_10mm.unwrap(), n.segments, n.length_mm)).collect());
            let mut w: Vec<&quality::NetStats> = r.nets.iter().filter(|n| !n.poured && n.widths_mm.len() > 3).collect();
            w.sort_by_key(|n| std::cmp::Reverse(n.widths_mm.len()));
            list("nets of more than 3 widths:", w.iter().map(|n| format!("{} {:?} mm", n.net, n.widths_mm)).collect());
            let mut pw: Vec<&quality::NetStats> = r.nets.iter().filter(|n| !n.poured && n.pads >= 8 && n.narrowest_mm <= 0.2 && n.length_mm > 100.0).collect();
            pw.sort_by(|a, c| c.length_mm.total_cmp(&a.length_mm));
            list("long thin nets with 8 or more pads (a rail routed as a signal?):", pw.iter().map(|n| format!("{} {} mm, narrowest {} mm, {} pads{}", n.net, n.length_mm, n.narrowest_mm, n.pads, if n.power { "" } else { "; not marked power in pcb.toml" })).collect());
            list("top tracks directly over a bottom track of another net:", r.broadside.iter().filter(|x| x.mm >= 3.0).map(|x| format!("{} over {}: {} mm", x.top, x.bottom, x.mm)).collect());
            list("critical nets' outer track with no ground fill beneath:", r.unreferenced.iter().map(|x| format!("{}: {} of {} mm", x.net, x.bare_mm, x.track_mm)).collect());
            list("[[return_path]] track with no fill beneath, or over a split:", r.return_path.iter().filter(|x| x.bare_mm > 0.0 || x.planes.len() > 1).map(|x| format!("{} on {} over {}: {} of {} mm bare; planes {}", x.net, x.layer, x.reference, x.bare_mm, x.track_mm, x.planes.join(", "))).collect());
            list("pours:", r.pours.iter().map(|x| format!("{} {}: {} pieces, {} small, largest {} mm²", x.net, x.layer, x.pieces, x.small, x.largest_mm2)).collect());
            if l.project.quality.is_none() {
                h += "no [quality] limits in pcb.toml: nothing here fails pcb check\n";
            } else {
                list(&format!("over a [quality] limit ({}):", r.over.len()), r.over.iter().map(|(_, m)| m.clone()).collect());
            }
            Ok(Reply { outcome: Outcome::Done, human: h.trim_end().to_string(), data: serde_json::to_value(&r)?, warnings: vec![], error: None, written: None })
        }
        Cmd::Check { project: proj, work, fab } => {
            let l = project::load(&project::locate(&proj))?;
            let r = check::run_with(&l, std::path::Path::new(&work), fab)?;
            let mut h = format!("{} findings against {}, {} unwaived", r.findings.len(), r.fab, r.unwaived);
            for f in &r.findings {
                h += &format!("\n  {} {}: {}", if f.waived.is_some() { "waived" } else { "FAIL  " }, f.check, f.message);
            }
            // what the name-reading checks found to judge: a rule that read nothing of a part passes it in silence
            if !r.read.circuit.is_empty() {
                let mut by_rule: std::collections::BTreeMap<&str, Vec<&str>> = std::collections::BTreeMap::new();
                for item in &r.read.circuit {
                    let (rule, what) = item.split_once(' ').unwrap_or((item, ""));
                    by_rule.entry(rule).or_default().push(what);
                }
                h += &format!("
  read   circuit: {}", by_rule.iter().map(|(rule, v)| format!("{rule} {}", v.join(", "))).collect::<Vec<_>>().join("; "));
            }
            if !r.read.decap_loops.is_empty() {
                h += &format!("
  read   decoupling loops: {}", r.read.decap_loops.iter().map(|l| format!("{} {} {} mm through {}", l.ic, l.net, l.mm, l.cap)).collect::<Vec<_>>().join("; "));
            }
            let mut warnings: Vec<contract::Warning> = r.unused_waivers.iter().map(|w| contract::warn("waiver-unused", format!("waiver {w}"))).collect();
            warnings.extend(r.warnings.iter().cloned());
            Ok(Reply { outcome: if r.unwaived == 0 { Outcome::Done } else { Outcome::Rejected }, error: None, written: None, warnings, human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::Sync { project: proj, rip, refit, work, out } => {
            let l = project::load(&project::locate(&proj))?;
            let out = out.unwrap_or_else(|| l.board_path().to_string_lossy().to_string());
            let r = sync::run(&l, rip, refit, std::path::Path::new(&work), &out)?;
            let h = format!(
                "wrote {}{}: {} nets, {} pin names checked; added {}, replaced {}, removed {}, renetted {}; ripped {} segments and {} vias on {:?}",
                r.written, if r.created_board { " (new board)" } else { "" }, r.nets, r.pins_checked, r.added.len(), r.replaced.len(), r.removed.len(), r.renetted.len(), r.ripped_segments, r.ripped_vias, r.ripped_nets
            );
            Ok(Reply { outcome: Outcome::Done, error: None, written: Some(r.written.clone()), warnings: r.warnings.clone(), human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::Place { project: proj, refs, suggest, work, out } => {
            let l = project::load(&project::locate(&proj))?;
            let only: Vec<String> = refs.split(',').filter(|s| !s.is_empty()).map(String::from).collect();
            if suggest {
                if out.is_some() {
                    return Err(contract::refused("usage", "pcb place --suggest writes no board; leave --out off".to_string()));
                }
                let r = place::suggest(&l, &only, std::path::Path::new(&work))?;
                let h = format!("{} [[place]] entries for parts with none ({} where they are, {} found a place), {} with no suggestion; no board written\n\n{}", r.suggested.len(), r.suggested.iter().filter(|s| s.basis == "where it is").count(), r.suggested.iter().filter(|s| s.basis != "where it is").count(), r.unsuggested.len(), r.toml.trim_end());
                return Ok(Reply { outcome: Outcome::Done, error: None, written: None, warnings: r.warnings.clone(), human: h, data: serde_json::to_value(&r)? });
            }
            let out = out.unwrap_or_else(|| l.board_path().to_string_lossy().to_string());
            let r = place::run(&l, &only, std::path::Path::new(&work), &out)?;
            let h = format!(
                "wrote {}: moved {}, {} already in place, locked {:?}; ripped {} segments and {} vias; DRC {} -> {}\nregressions:\n  {}\nallowed:\n  {}",
                r.written, r.moved.len(), r.unchanged, r.locked, r.ripped_segments, r.ripped_vias, r.drc_total_before, r.drc_total_after, r.regressions.join("\n  "), r.allowed.join("\n  ")
            );
            Ok(Reply { outcome: if r.regressions.is_empty() { Outcome::Done } else { Outcome::Rejected }, error: None, written: Some(r.written.clone()), warnings: r.warnings.clone(), human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::Drawing { kind, project: proj, status, rev, out } => {
            let l = project::load(&project::locate(&proj))?;
            let rev = rev.unwrap_or_else(|| l.project.project.version.clone());
            let r = drawing::run(&l, &kind, &status, &rev, &out)?;
            let mut warnings = vec![];
            if !r.omitted_labels.is_empty() {
                warnings.push(contract::warn("labels-omitted", format!("{} designator(s) would overlap other text and are left off the views (the table lists them): {}", r.omitted_labels.len(), r.omitted_labels.join(", "))));
            }
            let h = format!("wrote {} files to {out}: scale {}, {} table rows, {} ordinates, {} overlapping texts", r.files.len(), r.scale, r.table_rows, r.ordinates.len(), r.overlaps);
            Ok(Reply { outcome: if r.overlaps == 0 { Outcome::Done } else { Outcome::Rejected }, error: None, written: Some(out.clone()), warnings, human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::Symbol { codes, project: proj, live, out } => {
            let l = project::load(&project::locate(&proj))?;
            let r = symbol::run(&l, &codes, live, out.as_deref())?;
            let mut h = format!("wrote {}: {} symbol(s){}", r.written, r.symbols.len(), if live { format!(" ({} fetched)", r.fetched) } else { String::new() });
            for m in &r.symbols {
                h += &format!("\n  {:<10} {} ({} pins{}{}), footprint {}", m.lcsc, m.name, m.pins, if m.units > 1 { format!(", {} units", m.units) } else { String::new() }, if m.renamed.is_empty() { String::new() } else { format!(", pins {} named by pcb.toml", m.renamed.join(", ")) }, m.footprint);
            }
            Ok(Reply { outcome: Outcome::Done, error: None, written: Some(r.written.clone()), warnings: r.warnings.clone(), human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::Search { words, package, standard, limit } => {
            let r = parts::search(&words.join(" "), package.as_deref(), standard, limit)?;
            let mut h = format!("{} part(s) for {:?}{}", r.hits.len(), r.query, r.package.as_ref().map(|p| format!(" in {p}")).unwrap_or_default());
            let row = |q: &parts::Hit| format!("\n  {:<10} {:<9} {:<12} stock {:>9} {:>8}  {} {}", q.lcsc, q.library, q.package, q.stock, q.price_usd.map(|p| format!("${p}")).unwrap_or_default(), q.mpn, if q.economic { "" } else { "(Standard assembly only)" });
            for q in &r.hits {
                h += &row(q);
            }
            let mut warnings = vec![];
            if !r.basic_in_other_packages.is_empty() {
                h += "\nBasic parts in other packages:";
                for q in &r.basic_in_other_packages {
                    h += &row(q);
                }
                warnings.push(contract::warn("basic-other-package", format!("no Basic or Preferred part for {:?} in {}; Basic parts exist in {}", r.query, r.package.as_deref().unwrap_or(""), r.basic_in_other_packages.iter().map(|q| format!("{} ({})", q.package, q.lcsc)).collect::<Vec<_>>().join(", "))));
            }
            if r.standard_only_left_out > 0 {
                warnings.push(contract::warn("standard-only", format!("{} part(s) that need Standard assembly are left out; --standard lists them", r.standard_only_left_out)));
            }
            Ok(Reply { outcome: Outcome::Done, error: None, written: None, warnings, human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::Parts { project: proj, live, work } => {
            let l = project::load(&project::locate(&proj))?;
            let r = parts::run(&l, live, std::path::Path::new(&work))?;
            let mut h = format!("{} parts{}, {} footprints matched, {} findings", r.parts.len(), if live { format!(" ({} fetched)", r.fetched) } else { String::new() }, r.solved.len(), r.findings.len());
            for q in &r.parts {
                h += &format!("\n  {:<10} {:<8} stock {:>8} need {:>4} {}", q.lcsc, q.library.as_deref().unwrap_or("?"), q.stock.map(|x| x.to_string()).unwrap_or("?".into()), q.need, q.refs.join(","));
            }
            for f in &r.findings {
                h += &format!("\n  FAIL {}: {}", f.item, f.message);
            }
            Ok(Reply { outcome: if r.findings.is_empty() { Outcome::Done } else { Outcome::Rejected }, error: None, written: None, warnings: r.warnings.clone(), human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::Gate { action, name, project: proj, work } => {
            let l = project::load(&project::locate(&proj))?;
            let r = match (action.as_str(), name.as_deref()) {
                ("status", None) => gates::status(&l)?,
                ("pass", Some(n)) => gates::pass(&l, n, std::path::Path::new(&work))?,
                _ => return Err(contract::refused("usage", "pcb gate status, or pcb gate pass NAME".to_string())),
            };
            let mut h = match &r.passed {
                Some(n) => format!("gate {n} passed; inputs {}", r.inputs),
                None => format!("inputs {}", r.inputs),
            };
            for g in &r.gates {
                h += &format!("\n  {}: version {}, passed {}, {}", g.name, g.version, g.passed, if g.fresh { "fresh".to_string() } else { format!("stale ({})", g.why.clone().unwrap_or_default()) });
            }
            let written = r.passed.as_ref().map(|_| l.path.display().to_string());
            Ok(Reply { outcome: Outcome::Done, error: None, written, warnings: vec![], human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::Release { project: proj, out, work } => {
            let l = project::load(&project::locate(&proj))?;
            let r = release::run(&l, &out, std::path::Path::new(&work))?;
            let mut h = format!("{} files in {}: {} BOM lines, {} CPL rows, {} footprints left out", r.files.len(), r.written, r.bom_lines, r.cpl_rows, r.left_out.len());
            for f in &r.files {
                h += &format!("\n  {}  {}", f.sha256, f.name);
            }
            if let Some(o) = &r.order_options {
                h += &format!("\n  order with: {o}");
            }
            for x in &r.problems {
                h += &format!("\n  FAIL {x}");
            }
            let outcome = if r.problems.is_empty() { Outcome::Done } else { Outcome::Rejected };
            let mut warnings = r.warnings.clone();
            if r.bottom_parts > 0 {
                warnings.push(contract::warn("bottom-cpl-unverified", format!("{} bottom-side parts in the CPL: their rotations are written as seen from the bottom (180 minus KiCad's angle, plus the part's offset), a rule JLCPCB does not publish; check them in JLCPCB's placement preview", r.bottom_parts)));
            }
            if !r.version_on_board {
                warnings.push(contract::warn("version-not-on-board", "no [[text]] entry prints the version on the board; add one with {version} (GUIDELINES: version on the board)".to_string()));
            }
            Ok(Reply { outcome, error: None, written: Some(r.written.clone()), warnings, human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::Paste { project: proj, work, out } => {
            let l = project::load(&project::locate(&proj))?;
            let out = out.unwrap_or_else(|| l.board_path().to_string_lossy().to_string());
            let r = paste::run(&l, &out, std::path::Path::new(&work))?;
            let rejected = !r.regressions.is_empty();
            let mut h = format!("{} paste rules ({} footprints restored, {} apertures removed from an earlier run)", r.rules.len(), r.restored_footprints, r.removed_apertures);
            for m in &r.rules {
                h += &format!("\n  {}: {} pads, {} apertures", m.pad, m.pads, m.apertures);
            }
            h += &format!("\nDRC {} -> {}; wrote {}", r.drc_total_before, r.drc_total_after, r.written);
            for g in &r.regressions {
                h += &format!("\n  worse: {g}");
            }
            let warnings: Vec<contract::Warning> = r.allowed.iter().map(|a| contract::warn("drc-allowed", format!("{a} (within pcb.toml drc_allow)"))).collect();
            Ok(Reply { outcome: if rejected { Outcome::Rejected } else { Outcome::Done }, error: None, written: Some(r.written.clone()), warnings, human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::Art { project: proj, work, out } => {
            let l = project::load(&project::locate(&proj))?;
            let out = out.unwrap_or_else(|| l.board_path().to_string_lossy().to_string());
            let r = art::run(&l, &out, std::path::Path::new(&work))?;
            let rejected = !r.regressions.is_empty();
            let mut h = format!("{} artwork entries ({} groups removed from an earlier run)", r.art.len(), r.removed_groups);
            for a in &r.art {
                h += &format!("\n  {}: {} polygons, {} pieces, {} mm² on {}", a.name, a.polygons, a.pieces, a.area_mm2, a.layers.join(", "));
            }
            h += &format!("\nDRC {} -> {}; wrote {}", r.drc_total_before, r.drc_total_after, r.written);
            for g in &r.regressions {
                h += &format!("\n  worse: {g}");
            }
            let warnings: Vec<contract::Warning> = r.allowed.iter().map(|a| contract::warn("drc-allowed", format!("{a} (within pcb.toml drc_allow)"))).collect();
            Ok(Reply { outcome: if rejected { Outcome::Rejected } else { Outcome::Done }, error: None, written: Some(r.written.clone()), warnings, human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::Zone { project: proj, work, out } => {
            let l = project::load(&project::locate(&proj))?;
            let out = out.unwrap_or_else(|| l.board_path().to_string_lossy().to_string());
            let r = zone::run(&l, &out, std::path::Path::new(&work))?;
            let rejected = !r.regressions.is_empty();
            let mut h = format!("{} zones ({} zones and {} stitching vias removed from an earlier run), {} pad overrides, {} net ties", r.zones.len(), r.removed_zones, r.removed_stitch_vias, r.pad_overrides.len(), r.net_ties.len());
            for (net, k) in &r.stitch_vias {
                h += &format!(", {k} {net} stitching vias");
            }
            h += &format!("\nDRC {} -> {}; wrote {}", r.drc_total_before, r.drc_total_after, r.written);
            for a in &r.allowed {
                h += &format!("\n  allowed: {a}");
            }
            for g in &r.regressions {
                h += &format!("\n  worse: {g}");
            }
            let mut warnings: Vec<contract::Warning> = r.allowed.iter().map(|a| contract::warn("drc-allowed", format!("{a} (within pcb.toml drc_allow)"))).collect();
            warnings.extend(r.fill_overlaps.iter().map(|s| contract::warn("fill-overlap", format!("{s}; give one of them its own priority (fill_priority, or the zone's priority)"))));
            warnings.extend(r.stitch_unfilled.iter().map(|s| contract::warn("stitch-no-fill", format!("{s}: the net has no fill on this layer, so no stitching via can go anywhere"))));
            Ok(Reply { outcome: if rejected { Outcome::Rejected } else { Outcome::Done }, error: None, written: Some(r.written.clone()), warnings, human: h, data: serde_json::to_value(&r)? })
        }
        Cmd::CompareGerbers { a, b, explain, board, align, work } => {
            let v = gerber::compare(&a, &b, explain.as_deref(), board.as_deref(), align, std::path::Path::new(&work))?;
            let ok = v["ok"].as_bool().unwrap_or(false);
            let mut h = format!("{a} (new) against {b} (golden): {}", if ok { "every difference explained" } else { "unexplained differences" });
            if let Some(e) = v["error"].as_str() {
                h += &format!("\n  {e}");
            }
            for (k, l) in v["layers"].as_object().into_iter().flatten() {
                let un = l["unexplained"].as_array().map(|x| x.len()).unwrap_or(0);
                let ex = l["explained"].as_array().map(|x| x.len()).unwrap_or(0);
                h += &format!("\n  {k}: {} mm² against {} mm², {ex} explained, {un} unexplained", l["a_mm2"], l["b_mm2"]);
            }
            let dr = &v["drill"];
            h += &format!("\n  drill: {} against {} holes, {} matched", dr["a"], dr["b"], dr["matched"]);
            let warnings: Vec<contract::Warning> = v["missing"].as_array().into_iter().flatten().filter_map(|m| m.as_str()).map(|m| contract::warn("layer-missing", format!("{m} is in only one of the two sets"))).collect();
            Ok(Reply { outcome: if ok { Outcome::Done } else { Outcome::Rejected }, error: None, written: None, warnings, human: h, data: v })
        }
        Cmd::Diff { a, b, png } => {
            let (ba, bb) = (diff::load(&a)?, diff::load(&b)?);
            let d = diff::diff(&ba, &bb, &a, &b);
            let mut human = if d.identical { format!("{a} and {b}: no change") } else { format!("{a} -> {b}") };
            for f in &d.footprints {
                human += &format!("\n  {} {}", f.reference, f.change);
            }
            for (net, c) in &d.copper {
                human += &format!("\n  {net}: +{} tracks ({:.2} mm) -{} tracks ({:.2} mm), +{} -{} vias", c.tracks_added, c.length_added_mm, c.tracks_removed, c.length_removed_mm, c.vias_added, c.vias_removed);
            }
            if !d.nets_added.is_empty() || !d.nets_removed.is_empty() {
                human += &format!("\n  nets added {:?}, removed {:?}", d.nets_added, d.nets_removed);
            }
            if !d.zones_added.is_empty() || !d.zones_removed.is_empty() {
                human += &format!("\n  zones added {:?}, removed {:?}", d.zones_added, d.zones_removed);
            }
            if d.outline_changed {
                human += "\n  board outline changed";
            }
            let warnings: Vec<contract::Warning> = d.repeated_refs.iter().map(|r| contract::warn("repeated-ref", format!("reference {r} appears more than once; repeats are matched in file order as {r}#2, {r}#3 ..."))).collect();
            let written = match &png {
                Some(p) => {
                    let o = render::Opts { region: None, highlight: d.copper.keys().cloned().collect(), scale: 20.0, labels: false };
                    render::png(&bb, &o, p)?;
                    Some(p.clone())
                }
                None => None,
            };
            Ok(Reply { outcome: Outcome::Done, error: None, written, warnings, human, data: serde_json::to_value(&d)? })
        }
        Cmd::Edit { board, ops, work, out, project: proj } => {
            let text = if ops == "-" {
                let mut t = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut t)?;
                t
            } else if !std::path::Path::new(&ops).is_file() {
                return Err(contract::refused("usage", format!("--ops {ops}: no such file")));
            } else {
                std::fs::read_to_string(&ops).map_err(|e| contract::failed("io", format!("reading {ops}: {e}")))?
            };
            let list = edit::parse_ops(&text)?;
            let out = out.unwrap_or_else(|| board.clone());
            let allow: Vec<project::DrcAllow> = match &proj {
                Some(pr) => {
                    let l = project::load(&project::locate(pr))?;
                    let nets: std::collections::BTreeSet<&String> = l.project.zone.iter().map(|z| &z.net).collect();
                    nets.into_iter()
                        .flat_map(|n| ["via_dangling", "track_dangling", "unconnected_items"].map(|k| project::DrcAllow { kind: k.into(), nets: vec![n.clone()], max: usize::MAX, why: "a net with a zone, joined by the next pcb zone".into() }))
                        .collect()
                }
                None => vec![],
            };
            let r = edit::run(&board, &list, &out, std::path::Path::new(&work), &allow)?;
            let rejected = !r.regressions.is_empty();
            let mut human = r.ops.join("\n");
            human += &format!("\nDRC {} -> {}", r.drc_total_before, r.drc_total_after);
            if rejected {
                human += &format!("\nrejected, written to {}: {}", r.written, r.regressions.join("; "));
            }
            let written = r.written.clone();
            Ok(Reply { outcome: if rejected { Outcome::Rejected } else { Outcome::Done }, error: None, written: Some(written), warnings: vec![], human, data: serde_json::to_value(&r)? })
        }
        Cmd::Render { board, region, highlight, scale, no_labels, look, project: proj, side, width, height, work, out } => {
            if look {
                if region.is_some() || !highlight.is_empty() || no_labels {
                    return Err(contract::refused("usage", "--look draws the whole board as made; --region, --highlight and --no-labels belong to the plain render".to_string()));
                }
                let l = project::load(&project::locate(&proj))?;
                let problems = project::check(&l.project);
                if !problems.is_empty() {
                    return Err(contract::refused("config", problems.join("; ")));
                }
                let mut warnings = vec![];
                let finish = match &l.project.finish {
                    Some(f) => f.clone(),
                    None => {
                        warnings.push(contract::warn("finish-unset", "pcb.toml has no [finish]; rendered green mask, white silkscreen, lead-free HASL".to_string()));
                        project::Finish { mask: "green".into(), silk: "white".into(), copper: "hasl-lead-free".into() }
                    }
                };
                render::look(&board, &finish, l.project.project.layers, &render::Look { side: side.clone(), width, height }, std::path::Path::new(&work), &out)?;
                let human = format!("wrote {out}: {side}, {}", finish.order_options());
                return Ok(Reply { outcome: Outcome::Done, error: None, written: Some(out.clone()), warnings, human, data: json!({ "side": side, "finish": finish, "order_options": finish.order_options() }) });
            }
            let b = Board::load(&board)?;
            let o = render::Opts {
                region: region.as_deref().map(parse_region).transpose()?,
                highlight: highlight.split(',').filter(|s| !s.is_empty()).map(String::from).collect(),
                scale,
                labels: !no_labels,
            };
            render::png(&b, &o, &out)?;
            Ok(Reply { outcome: Outcome::Done, error: None, written: Some(out.clone()), warnings: vec![], human: format!("wrote {out}"), data: json!({}) })
        }
        Cmd::PlaceAudit {
            board,
            ic,
            ground,
            front,
            via_search,
            track,
            clear,
            via,
            edge,
            chain,
            rf_track,
            ties,
            route_check,
            escape,
            no_escape,
            group,
            lift,
            radius,
            step,
            max_orders,
            top,
        } => {
            let b = Board::load(&board)?;
            let opts = place_audit::AuditOpts {
                ic,
                ground,
                front_mm: front,
                via_search_mm: via_search,
                track_mm: track,
                clearance_mm: clear,
                via_mm: via,
                edge_mm: edge,
                chain,
                rf_track_mm: rf_track,
                ties,
                route_check,
                escape,
                no_escape,
                group,
                lift,
                radius_mm: radius,
                step_mm: step,
                max_orders,
                top,
            };
            let rep = place_audit::run(&b, std::path::Path::new(&board), &opts)?;
            let mut warnings = vec![];
            if rep.summary.wrong_orientation > 0 {
                warnings.push(contract::warn("place-orientation", format!("{} part(s) have their ground pad facing the IC pin", rep.summary.wrong_orientation)));
            }
            if rep.summary.unreachable_gnd_vias > 0 {
                warnings.push(contract::warn("gnd-via-blocked", format!("{} ground pad(s) have no legal via site within {via_search} mm", rep.summary.unreachable_gnd_vias)));
            }
            if rep.summary.blocked_fronts > 0 {
                warnings.push(contract::warn("fanout-blocked", format!("{} IC signal pin(s) have blocked 0/+45/-45 deg fan-out fronts", rep.summary.blocked_fronts)));
            }
            let human = format!(
                "pcb place-audit: {} IC(s), {} wrong-orientation, {} unreachable GND via(s), {} blocked front(s)",
                rep.summary.ics_audited, rep.summary.wrong_orientation, rep.summary.unreachable_gnd_vias, rep.summary.blocked_fronts
            );
            Ok(Reply { outcome: Outcome::Done, error: None, written: None, warnings, human, data: serde_json::to_value(&rep)? })
        }
        Cmd::Corridor { board, from, to, layer, nets, width, gap, clearance } => {
            let b = Board::load(&board)?;
            let opts = corridor::CorridorOpts {
                from: shove::parse_xy(&from, "--from")?,
                to: shove::parse_xy(&to, "--to")?,
                layer,
                nets,
                width_mm: width,
                gap_mm: gap,
                clearance_mm: clearance,
            };
            let rep = corridor::run(&b, std::path::Path::new(&board), &opts)?;
            let human = format!(
                "pcb corridor ({}): available {:.3} mm, required {:.3} mm (deficit {:.3} mm) -> {}",
                rep.layer,
                rep.available_mm,
                rep.required_mm,
                rep.deficit_mm,
                if rep.fits { "fits" } else { "too narrow" }
            );
            Ok(Reply { outcome: Outcome::Done, error: None, written: None, warnings: vec![], human, data: serde_json::to_value(&rep)? })
        }
        Cmd::Fab { fab: fab_name, project: proj, tier, z0, zdiff, diff_gap, stackup: stackup_id, write_stackup, dru, write_dru, work } => {
            let opts = stackup::FabOpts {
                fab_name,
                project: proj.map(|p| project::locate(&p).to_string_lossy().to_string()),
                tier,
                single_ohms: z0,
                diff_ohms: zdiff,
                diff_gap_mm: diff_gap,
                stackup_id,
                write_stackup,
                sync_dru: dru,
                write_dru,
                work,
            };
            let rep = stackup::run(&opts)?;
            let mut warnings = vec![];
            if !rep.dru_conflicts.is_empty() {
                warnings.push(contract::warn("dru-conflict", format!("{} user .kicad_dru rule(s) loosen below fab minimums", rep.dru_conflicts.len())));
            }
            let human = format!(
                "pcb fab {} ({} layers, tier {}): stackup {}, {} proposal(s), {} tier note(s), {} dru conflict(s)",
                rep.fab,
                rep.layers,
                rep.tier,
                rep.chosen_stackup.as_deref().unwrap_or("none"),
                rep.proposals.len(),
                rep.tier_notes.len(),
                rep.dru_conflicts.len()
            );
            Ok(Reply { outcome: Outcome::Done, error: None, written: rep.written.clone(), warnings, human, data: serde_json::to_value(&rep)? })
        }
        Cmd::Sch { action, input, symbol, rot, libs, expect, partial, out, no_erc, work } => match action.as_str() {
            "pins" => {
                let syms = sch::cmd_pins(std::path::Path::new(&input), symbol.as_deref(), rot)?;
                let human = format!("pcb sch pins: {} symbol(s) in {input}", syms.len());
                Ok(Reply { outcome: Outcome::Done, error: None, written: None, warnings: vec![], human, data: json!({ "action": "pins", "symbols": syms }) })
            }
            "check" => {
                let rep = sch::cmd_check(std::path::Path::new(&input), &libs, expect.as_deref().map(std::path::Path::new), partial)?;
                let human = format!(
                    "pcb sch check: {} ({}, {} parts, {} nets, {} finding(s), {} advice)",
                    if rep.clean { "PLAN CLEAN" } else { "findings" },
                    rep.paper,
                    rep.part_count,
                    rep.net_count,
                    rep.findings.len(),
                    rep.advice.len()
                );
                Ok(Reply {
                    outcome: if rep.clean { Outcome::Done } else { Outcome::Rejected },
                    error: None,
                    written: None,
                    warnings: vec![],
                    human,
                    data: serde_json::to_value(&rep)?,
                })
            }
            "build" => {
                let out_path = out.as_deref().ok_or_else(|| contract::refused("usage", "pcb sch build requires -o OUT.kicad_sch"))?;
                let rep = sch::cmd_build(
                    std::path::Path::new(&input),
                    std::path::Path::new(out_path),
                    &libs,
                    expect.as_deref().map(std::path::Path::new),
                    !no_erc,
                    std::path::Path::new(&work),
                )?;
                let human = if let Some(ref w) = rep.written {
                    format!("pcb sch build: wrote {w} ({}, {} parts, {} nets, clean={})", rep.paper, rep.part_count, rep.net_count, rep.clean)
                } else {
                    format!("pcb sch build rejected: {} finding(s)", rep.findings.len())
                };
                Ok(Reply {
                    outcome: if rep.clean { Outcome::Done } else { Outcome::Rejected },
                    error: None,
                    written: rep.written.clone(),
                    warnings: vec![],
                    human,
                    data: serde_json::to_value(&rep)?,
                })
            }
            other => Err(contract::refused("usage", format!("unknown sch action {other:?}; use pins, check or build"))),
        },
        Cmd::Sim { action, input, analysis, signals, measures, overrides, break_nodes, param, values, waves, ac, netlist_only, ngspice, work } => {
            let mut ovs = vec![];
            for o in &overrides {
                let (k, v) = o.split_once('=').ok_or_else(|| contract::refused("usage", format!("bad --set {o:?}: use REF=VAL")))?;
                ovs.push((k.trim().to_string(), v.trim().to_string()));
            }
            match action.as_str() {
                "run" => {
                    let rep = sim::cmd_run(std::path::Path::new(&input), &analysis, &signals, &measures, &ovs, waves, netlist_only, &ngspice, std::path::Path::new(&work))?;
                    let human = format!("pcb sim run ({}): {} signal(s), {} measure(s)", rep.analysis, rep.signals.len(), rep.measures.len());
                    Ok(Reply { outcome: Outcome::Done, error: None, written: None, warnings: vec![], human, data: serde_json::to_value(&rep)? })
                }
                "loopgain" => {
                    let bn = break_nodes.as_deref().ok_or_else(|| contract::refused("usage", "pcb sim loopgain requires --break NODE_X,NODE_Y"))?;
                    let (nx, ny) = bn.split_once(',').ok_or_else(|| contract::refused("usage", "--break must be NODE_X,NODE_Y"))?;
                    let rep = sim::cmd_loopgain(std::path::Path::new(&input), nx.trim(), ny.trim(), &analysis, waves, &ngspice, std::path::Path::new(&work))?;
                    let human = format!(
                        "pcb sim loopgain ({}, {}): DC {:?} dB, f0 {:?} Hz, PM {:?} deg, GM {:?} dB",
                        rep.break_nodes[0], rep.break_nodes[1], rep.dc_gain_db, rep.crossover_hz, rep.phase_margin_deg, rep.gain_margin_db
                    );
                    Ok(Reply { outcome: Outcome::Done, error: None, written: None, warnings: vec![], human, data: serde_json::to_value(&rep)? })
                }
                "sweep" => {
                    let p = param.as_deref().ok_or_else(|| contract::refused("usage", "pcb sim sweep requires --param NAME"))?;
                    let rep = sim::cmd_sweep(std::path::Path::new(&input), p, &values, &analysis, &measures, &ngspice, std::path::Path::new(&work))?;
                    let human = format!("pcb sim sweep ({}): {} point(s)", rep.param, rep.rows.len());
                    Ok(Reply { outcome: Outcome::Done, error: None, written: None, warnings: vec![], human, data: serde_json::to_value(&rep)? })
                }
                "measure" => {
                    let rep = sim::cmd_measure_file(std::path::Path::new(&input), &signals, ac, &measures, waves)?;
                    let human = format!("pcb sim measure: {} measure(s) from {input}", rep.measures.len());
                    Ok(Reply { outcome: Outcome::Done, error: None, written: None, warnings: vec![], human, data: serde_json::to_value(&rep)? })
                }
                other => Err(contract::refused("usage", format!("unknown sim action {other:?}; use run, loopgain, sweep or measure"))),
            }
        }
        Cmd::ReviewPacket { project: proj, limit, all, record, out, work } => {
            let l = project::load(&project::locate(&proj))?;
            let rep = review_packet::run(
                &l,
                limit,
                all,
                record.as_deref().map(std::path::Path::new),
                out.as_deref().map(std::path::Path::new),
                std::path::Path::new(&work),
            )?;
            let rejected = rep.judged.as_ref().is_some_and(|j| j.blockers > 0);
            let human = format!(
                "pcb review-packet ({} v{}): {}/{} review-worthy part(s) shown ({} total){}",
                rep.project,
                rep.version,
                rep.shown,
                rep.review_worthy,
                rep.total_components,
                rep.judged.as_ref().map(|j| format!(", judged verdict: {} ({} blocker, {} should-fix)", j.verdict, j.blockers, j.should_fix)).unwrap_or_default()
            );
            Ok(Reply {
                outcome: if rejected { Outcome::Rejected } else { Outcome::Done },
                error: None,
                written: rep.written.clone(),
                warnings: vec![],
                human,
                data: serde_json::to_value(&rep)?,
            })
        }
        Cmd::Sipi { project: proj } => {
            let l = project::load(&project::locate(&proj))?;
            let problems = project::check(&l.project);
            if !problems.is_empty() {
                return Err(contract::refused("config", problems.join("; ")));
            }
            let rep = si_pi::run(&l)?;
            let rejected = !rep.findings.is_empty();
            let human = format!(
                "pcb sipi ({}): {} IR-drop net(s), {} impedance net(s), {} parallel pair(s), {} finding(s)",
                rep.stackup_source,
                rep.ir_drop.len(),
                rep.impedance.len(),
                rep.crosstalk.len(),
                rep.findings.len()
            );
            Ok(Reply {
                outcome: if rejected { Outcome::Rejected } else { Outcome::Done },
                error: None,
                written: None,
                warnings: vec![],
                human,
                data: serde_json::to_value(&rep)?,
            })
        }
        Cmd::Mechanical { project: proj, export_step } => {
            let l = project::load(&project::locate(&proj))?;
            let problems = project::check(&l.project);
            if !problems.is_empty() {
                return Err(contract::refused("config", problems.join("; ")));
            }
            let rep = mechanical::run(&l, export_step.as_deref())?;
            let rejected = !rep.findings.is_empty();
            let human = format!(
                "pcb mechanical: {}/{} part(s) with height, {} with 3D model, tallest top {:?} mm ({:?}), {} finding(s){}",
                rep.parts_with_height,
                rep.parts_total,
                rep.parts_with_3d_model,
                rep.tallest_top_mm,
                rep.tallest_top_ref,
                rep.findings.len(),
                rep.step_exported.as_ref().map(|p| format!(", wrote STEP {p} ({} bytes)", rep.step_bytes.unwrap_or(0))).unwrap_or_default()
            );
            Ok(Reply {
                outcome: if rejected { Outcome::Rejected } else { Outcome::Done },
                error: None,
                written: rep.step_exported.clone(),
                warnings: vec![],
                human,
                data: serde_json::to_value(&rep)?,
            })
        }
        Cmd::ExportHyp { board, out, fab: fab_arg, project: proj } => {
            let fab_name = match (fab_arg, proj) {
                (Some(f), _) => Some(f),
                (None, Some(pp)) => Some(project::load(&project::locate(&pp))?.project.project.fab),
                (None, None) => None,
            };
            let rep = hyp::export_file(std::path::Path::new(&board), std::path::Path::new(&out), fab_name.as_deref())?;
            let human = format!(
                "pcb export-hyp: wrote {} ({} bytes, {} layers, {} devices, {} nets, {} segs, {} vias, {} pours)",
                rep.out, rep.bytes, rep.layers, rep.devices, rep.nets, rep.segments, rep.vias, rep.polygons
            );
            Ok(Reply {
                outcome: Outcome::Done,
                error: None,
                written: Some(rep.out.clone()),
                warnings: vec![],
                human,
                data: serde_json::to_value(&rep)?,
            })
        }
    }
}

/// `board` written relative to `dir` when it lies inside it, else as given.
/// `board` relative to `dir`, climbing with `..` where it must (review 8, 8). Both are made absolute and normalised
/// first; on another drive (Windows) the absolute path is returned.
fn relative(board: &std::path::Path, dir: &std::path::Path) -> String {
    use std::path::Component;
    let norm = |p: &std::path::Path| -> Vec<std::ffi::OsString> {
        let mut v: Vec<std::ffi::OsString> = vec![];
        for c in std::path::absolute(p).unwrap_or(p.to_path_buf()).components() {
            match c {
                Component::ParentDir => {
                    v.pop();
                }
                Component::CurDir => {}
                other => v.push(other.as_os_str().to_os_string()),
            }
        }
        v
    };
    let (b, d) = (norm(board), norm(dir));
    if b.first() != d.first() {
        return board.to_string_lossy().to_string();
    }
    let common = b.iter().zip(&d).take_while(|(x, y)| x == y).count();
    let mut out = std::path::PathBuf::new();
    for _ in common..d.len() {
        out.push("..");
    }
    for c in &b[common..] {
        out.push(c);
    }
    out.to_string_lossy().to_string()
}

/// `pcb status`: see the command's help.
fn status(proj: &str, no_drc: bool, work: &str) -> Result<Reply> {
    let path = project::locate(proj);
    // a file that does not parse is refused with its message as the one problem, so problems are always in one place
    let l = match project::load(&path) {
        Ok(l) => l,
        Err(e) if contract::classify(&e).1 == "config" => {
            let msg = format!("{e:#}");
            return Ok(Reply { outcome: Outcome::Refused, error: Some(("config".into(), msg.clone())), written: None, warnings: vec![], human: format!("refused [config]: {msg}"), data: json!({ "file": path.display().to_string(), "problems": [msg] }) });
        }
        Err(e) => return Err(e),
    };
    let p = &l.project;
    let problems = project::check(p);
    let mut warnings = vec![];
    let dir = path.parent().unwrap_or(std::path::Path::new(".")).to_path_buf();
    // VERSION beside pcb.toml or one folder up (a project keeps pcb.toml in design/); TAGS.tsv at the repository top
    let version_file = [dir.join("VERSION"), dir.join("..").join("VERSION")].into_iter().find(|f| f.exists());
    let version_json = match &version_file {
        Some(f) => {
            let v = std::fs::read_to_string(f).unwrap_or_default().trim().to_string();
            if v != p.project.version {
                warnings.push(contract::warn("version-mismatch", format!("pcb.toml says {}, {} says {v}", p.project.version, f.display())));
            }
            json!({ "path": f.display().to_string(), "value": v, "matches": v == p.project.version })
        }
        None => serde_json::Value::Null,
    };
    // a project in its own repository tags v<x.y.z>; one in a shared repository <name>-v<x.y.z>
    let tag = format!("{}-v{}", p.project.name, p.project.version);
    let short_tag = format!("v{}", p.project.version);
    let tags_tsv = std::path::absolute(&dir).ok().and_then(|d| d.ancestors().map(|a| a.join("TAGS.tsv")).find(|f| f.exists()));
    let tag_json = match &tags_tsv {
        Some(f) => {
            let text = std::fs::read_to_string(f).unwrap_or_default();
            let has = |t: &str| text.lines().any(|l| l.split('\t').next() == Some(t));
            let prefixed = text.lines().any(|l| l.starts_with(&format!("{}-", p.project.name)));
            let tag = if has(&tag) || (prefixed && !has(&short_tag)) { tag } else { short_tag };
            json!({ "tag": tag, "file": f.display().to_string(), "recorded": has(&tag) })
        }
        None => json!({ "tag": tag, "file": null, "recorded": false }),
    };
    let bp = l.board_path();
    // a board the file names but that is not there is the file's problem, not a tool failure (review 8, 12)
    if !bp.exists() {
        let msg = format!("project.board: no file {}{}", bp.display(), if p.project.netlist.is_some() { "; pcb sync makes it from the netlist and [outline]" } else { "" });
        // every problem in the message, not the missing board alone: 0.8.0 left a wrong version pin to the JSON
        let all: Vec<String> = problems.iter().cloned().chain([msg]).collect();
        let msg = all.join("; ");
        return Ok(Reply { outcome: Outcome::Refused, error: Some(("config".into(), msg.clone())), written: None, warnings, human: format!("refused [config]: {msg}"), data: json!({ "file": path.display().to_string(), "problems": all }) });
    }
    let b = Board::load(&bp.to_string_lossy())?;
    warnings.extend(project::check_against(p, &b));
    let drc = if no_drc {
        serde_json::Value::Null
    } else {
        crate::gate::make_work(std::path::Path::new(work))?;
        match kicad::drc_counts(std::path::Path::new(work), &bp.to_string_lossy(), "status_drc") {
            Ok(m) => json!({ "total": m.values().sum::<usize>(), "by_key": m }),
            Err(e) => {
                warnings.push(contract::warn("drc-not-run", format!("{e:#}")));
                serde_json::Value::Null
            }
        }
    };
    let data = json!({
        "project": &p.project, "file": path.display().to_string(), "schema": p.schema, "problems": problems,
        "version_file": version_json, "tag": tag_json, "gates": &p.gates, "decisions": &p.decisions,
        "board": { "path": bp.display().to_string(), "copper_layers": b.copper_layers, "footprints": b.footprints.len(), "nets": b.nets.len(), "tracks": b.tracks.len(), "vias": b.vias.len(), "zones": b.zones.len() },
        "drc": drc,
    });
    let mut human = format!("{} {} ({})\n  board {}: {} footprints, {} nets\n", p.project.name, p.project.version, path.display(), bp.display(), b.footprints.len(), b.nets.len());
    human += &format!("  gates: {}\n  decisions: {}\n", if p.gates.is_empty() { "none".to_string() } else { p.gates.keys().cloned().collect::<Vec<_>>().join(", ") }, p.decisions.len());
    if let Some(t) = data["drc"]["total"].as_u64() {
        human += &format!("  DRC: {t} items\n");
    }
    for e in &problems {
        human += &format!("  problem: {e}\n");
    }
    // a file with problems is refused, with everything else still reported
    let error = (!problems.is_empty()).then(|| ("config".to_string(), format!("{} problem(s) in {}", problems.len(), path.display())));
    Ok(Reply { outcome: if problems.is_empty() { Outcome::Done } else { Outcome::Refused }, error, written: None, warnings, human, data })
}

fn load_shove_project(proj: Option<&str>) -> Result<(std::collections::BTreeSet<String>, std::collections::BTreeMap<String, f64>, Vec<project::DrcAllow>)> {
    let Some(p) = proj else {
        return Ok((Default::default(), Default::default(), vec![]));
    };
    let l = project::load(&project::locate(p))?;
    let mut crit = std::collections::BTreeSet::new();
    let mut widths = std::collections::BTreeMap::new();
    for (net, rule) in &l.project.nets {
        if rule.class.as_deref() == Some("critical") {
            crit.insert(net.clone());
        }
        if let Some(w) = rule.width_mm {
            widths.insert(net.clone(), w);
        }
    }
    Ok((crit, widths, l.project.drc_allow.clone()))
}

#[allow(clippy::too_many_arguments)]
fn bottleneck_cmd(
    board: &str,
    nets: &[String],
    layers: &[String],
    width: Option<f64>,
    clearance: Option<f64>,
    via: Option<f64>,
    drill: Option<f64>,
    max_shove_mm: f64,
    proj: Option<&str>,
    unlock: bool,
) -> Result<Reply> {
    let (crit, widths, _) = load_shove_project(proj)?;
    let opts = shove::BottleneckOpts {
        nets,
        layers,
        width_mm: width,
        clearance_mm: clearance,
        via_mm: via,
        drill_mm: drill,
        max_shove_mm,
        critical_nets: &crit,
        net_widths: &widths,
        unlock,
    };
    let r = shove::bottleneck(board, &opts)?;
    let mut human = format!(
        "{} open net(s) on {} layer(s) (clearance {} mm)",
        r.open_nets,
        r.layers.len(),
        r.rules.clearance_mm
    );
    if !r.summary.is_empty() {
        let parts: Vec<String> = r.summary.iter().map(|(k, v)| format!("{k} {v}")).collect();
        human += &format!(": {}", parts.join(", "));
    }
    for n in &r.nets {
        let spare = match (n.spare_mm, n.needed_mm) {
            (Some(s), Some(nd)) => format!(", spare {s:.3} mm / need {nd:.3} mm"),
            _ => String::new(),
        };
        human += &format!("\n  {:<24} {:<14} islands {} gap {:.2} mm, {} blocker(s){spare}", n.net, n.verdict, n.islands, n.gap_mm, n.blockers.len());
    }
    Ok(Reply { outcome: Outcome::Done, error: None, written: None, warnings: vec![], human, data: serde_json::to_value(&r)? })
}

#[allow(clippy::too_many_arguments)]
fn shove_cmd(
    board: &str,
    nets: &[String],
    all: bool,
    waypoints: Option<&str>,
    drag_track: Option<&str>,
    drag_via: Option<&str>,
    to: Option<&str>,
    open_gap: Option<&str>,
    layer: Option<&str>,
    gap: Option<f64>,
    axis: &str,
    layers: &[String],
    width: Option<f64>,
    min_width: Option<f64>,
    clearance: Option<f64>,
    via: Option<f64>,
    drill: Option<f64>,
    max_shove_mm: f64,
    max_shoved_nets: usize,
    proj: Option<&str>,
    unlock: bool,
    ops_out: Option<&str>,
    dry_run: bool,
    work: &str,
    out: Option<&str>,
) -> Result<Reply> {
    let route_mode = !nets.is_empty() || all;
    let mode_count = usize::from(route_mode) + usize::from(drag_track.is_some()) + usize::from(drag_via.is_some()) + usize::from(open_gap.is_some());
    if mode_count != 1 {
        return Err(contract::refused("usage", "choose exactly one mode: --net/--all, --drag-track, --drag-via, or --open-gap"));
    }
    if !nets.is_empty() && all {
        return Err(contract::refused("usage", "--net and --all cannot be used together"));
    }
    if (ops_out.is_some() || dry_run) && out.is_some() {
        return Err(contract::refused("usage", "--out cannot be combined with --ops-out or --dry-run"));
    }
    if waypoints.is_some() && !(nets.len() == 1 && !all) {
        return Err(contract::refused("usage", "--waypoints requires a single --net"));
    }
    if (drag_track.is_some() || drag_via.is_some()) && to.is_none() {
        return Err(contract::refused("usage", "--drag-track and --drag-via require --to x,y"));
    }
    if to.is_some() && drag_track.is_none() && drag_via.is_none() {
        return Err(contract::refused("usage", "--to is only used with --drag-track or --drag-via"));
    }
    if open_gap.is_some() && (layer.is_none() || gap.is_none()) {
        return Err(contract::refused("usage", "--open-gap requires --layer and --gap"));
    }
    if (layer.is_some() || gap.is_some()) && open_gap.is_none() {
        return Err(contract::refused("usage", "--layer and --gap are only used with --open-gap"));
    }

    let mode = if route_mode {
        let wps = match waypoints {
            Some(s) => shove::parse_waypoints(s)?,
            None => vec![],
        };
        shove::ShoveMode::Route { nets: nets.to_vec(), all, waypoints: wps }
    } else if let Some(target) = drag_track {
        let to_p = shove::parse_xy(to.unwrap(), "--to")?;
        shove::ShoveMode::DragTrack { target: target.to_string(), to: to_p }
    } else if let Some(target) = drag_via {
        let to_p = shove::parse_xy(to.unwrap(), "--to")?;
        shove::ShoveMode::DragVia { target: target.to_string(), to: to_p }
    } else {
        let at_p = shove::parse_xy(open_gap.unwrap(), "--open-gap")?;
        shove::ShoveMode::OpenGap { at: at_p, layer: layer.unwrap().to_string(), gap_mm: gap.unwrap(), axis: axis.to_string() }
    };

    let (crit, widths, allow) = load_shove_project(proj)?;
    let opts = shove::ShoveOpts {
        mode,
        layers,
        width_mm: width,
        min_width_mm: min_width,
        clearance_mm: clearance,
        via_mm: via,
        drill_mm: drill,
        max_shove_mm,
        max_shoved_nets,
        unlock,
        dry_run,
        critical_nets: &crit,
        net_widths: &widths,
        drc_allow: &allow,
    };
    let out_path = out.unwrap_or(board);
    let r = shove::run(board, &opts, ops_out, out_path, std::path::Path::new(work))?;

    let mut warnings = vec![];
    for a in &r.allowed {
        warnings.push(contract::warn("drc-allowed", a.clone()));
    }
    if !r.blocked.is_empty() {
        warnings.push(contract::warn("shove-blocked", format!("could not complete: {}", r.blocked.join(", "))));
    }
    let rejected = !r.regressions.is_empty() || (!r.blocked.is_empty() && r.ops.is_empty());

    let mut human = format!("pcb shove ({}): {} edit op(s), {} neighbor net(s) shoved", r.mode, r.ops.len(), r.shoved_nets.len());
    for rn in &r.routed {
        let st = if rn.connected { "connected" } else { "blocked" };
        human += &format!("\n  {:<24} {st} ({} -> {} islands, +{} seg, +{} via)", rn.net, rn.before_islands, rn.after_islands, rn.segments_added, rn.vias_added);
    }
    for sn in &r.shoved_nets {
        human += &format!("\n  shoved {:<18} {} track(s), {} via(s), max {:.3} mm ({})", sn.net, sn.tracks_moved, sn.vias_moved, sn.max_displacement_mm, sn.method);
    }
    if let Some(ref w) = r.written {
        if ops_out.is_some() {
            human += &format!("\nwrote operations to {w}");
        } else {
            human += &format!("\nwrote {w}: DRC {} -> {}", r.drc_total_before, r.drc_total_after);
        }
    } else if dry_run {
        human += "\ndry-run: no board written";
    }
    if !r.allowed.is_empty() {
        human += &format!("\nallowed: {}", r.allowed.join("; "));
    }
    if !r.regressions.is_empty() {
        human += &format!("\nregressions: {}", r.regressions.join("; "));
    }

    Ok(Reply {
        outcome: if rejected { Outcome::Rejected } else { Outcome::Done },
        error: None,
        written: r.written.clone(),
        warnings,
        human,
        data: serde_json::to_value(&r)?,
    })
}

#[allow(clippy::too_many_arguments)]
fn tidy_cmd(
    board: &str,
    nets: &[String],
    layers: &[String],
    min_length: f64,
    angle_tol: f64,
    clearance: Option<f64>,
    proj: Option<&str>,
    unlock: bool,
    reroute: bool,
    ops_out: Option<&str>,
    dry_run: bool,
    teardrops: bool,
    teardrop_max_width: f64,
    work: &str,
    out: Option<&str>,
) -> Result<Reply> {
    if (ops_out.is_some() || dry_run) && out.is_some() {
        return Err(contract::refused("usage", "--out cannot be combined with --dry-run or --ops-out"));
    }
    if ops_out.is_some() && dry_run {
        return Err(contract::refused("usage", "--dry-run cannot be combined with --ops-out"));
    }
    let (crit, _, allow) = load_shove_project(proj)?;
    let opts = tidy::TidyOpts {
        nets,
        layers,
        min_length_mm: min_length,
        angle_tol_deg: angle_tol,
        clearance_mm: clearance,
        unlock,
        reroute,
        dry_run,
        teardrops,
        teardrop_max_width_mm: teardrop_max_width,
        critical_nets: &crit,
        drc_allow: &allow,
    };
    let out_path = out.unwrap_or(board);
    let r = tidy::run(board, &opts, ops_out, out_path, std::path::Path::new(work))?;

    let mut warnings = vec![];
    for a in &r.allowed {
        warnings.push(contract::warn("drc-allowed", a.clone()));
    }
    let rejected = !r.regressions.is_empty();

    let mut human = format!(
        "pcb tidy: off-45° segments {} -> {} ({:.2} -> {:.2} mm), {} chain(s) tidied, {} skipped ({} pass(es), {} edit op(s))",
        r.before_off_45_segments,
        r.after_off_45_segments,
        r.before_off_45_mm,
        r.after_off_45_mm,
        r.chains_tidied,
        r.chains_skipped,
        r.passes,
        r.ops.len(),
    );
    if r.locked_or_critical_skipped > 0 {
        human += &format!("\n  protected (locked or critical): {} off-45° segment(s) untouched", r.locked_or_critical_skipped);
    }
    for ns in r.nets.iter().filter(|n| n.chains_tidied > 0 || n.after_off_45 > 0).take(15) {
        let m = if ns.methods.is_empty() { String::new() } else { format!(" ({})", ns.methods.join("+")) };
        human += &format!("\n  {:<24} {} -> {} seg ({:.2} -> {:.2} mm){m}", ns.net, ns.before_off_45, ns.after_off_45, ns.before_mm, ns.after_mm);
    }
    if let Some(ref w) = r.written {
        if ops_out.is_some() {
            human += &format!("\nwrote operations to {w}");
        } else {
            human += &format!("\nwrote {w}: DRC {} -> {}", r.drc_total_before, r.drc_total_after);
        }
    } else if dry_run {
        human += "\ndry-run: no board written";
    }
    if !r.allowed.is_empty() {
        human += &format!("\nallowed: {}", r.allowed.join("; "));
    }
    if !r.regressions.is_empty() {
        human += &format!("\nregressions: {}", r.regressions.join("; "));
    }

    Ok(Reply {
        outcome: if rejected { Outcome::Rejected } else { Outcome::Done },
        error: None,
        written: r.written.clone(),
        warnings,
        human,
        data: serde_json::to_value(&r)?,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn relative_climbs_with_dotdot() {
        assert_eq!(super::relative(std::path::Path::new("/a/boards/b.kicad_pcb"), std::path::Path::new("/a/proj")), "../boards/b.kicad_pcb");
        assert_eq!(super::relative(std::path::Path::new("/a/proj/b.kicad_pcb"), std::path::Path::new("/a/proj")), "b.kicad_pcb");
        assert_eq!(super::relative(std::path::Path::new("/a/x/../proj/sub/b.kicad_pcb"), std::path::Path::new("/a/proj/./")), "sub/b.kicad_pcb");
    }
}
