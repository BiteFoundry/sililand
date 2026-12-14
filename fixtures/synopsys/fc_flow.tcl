# alu_top place & route in Fusion Compiler (fc_shell) or IC Compiler II
# (icc2_shell), written so that sililand can show every stage while it runs.
# Hand-written learning fixture for sililand (MIT); it needs a licensed
# Synopsys installation and your own NDM libraries to run.
#
#   sililand flow --tool fc_shell   fixtures/synopsys/fc_flow.tcl
#   sililand flow --tool icc2_shell fixtures/synopsys/fc_flow.tcl -- -output_log_file alu.log
#
# sililand starts `fc_shell [extra args...] -f fc_flow.tcl` with stdin closed
# and SILILAND_RUN_DIR set to a new, empty run folder. It shows a stage as soon
# as one of these files appears in that folder:
#
#   floorplan.def  place.def  cts.def  route.def    one slot each
#   *.gds *.gds2 *.gdsii *.oas *.oasis              the last slot (GDS)
#
# A file is read the moment it appears, so each one is written under a
# `.tmp` name and renamed when complete: a rename inside one folder is atomic,
# so the viewer never reads half a DEF. `.tmp` files are never read.

set here    [file dirname [file normalize [info script]]]
set run_dir $::env(SILILAND_RUN_DIR)

# Writes `name` into the run folder with `writer`, a command whose last
# argument is the file to write, then publishes it in one rename.
proc publish {writer name} {
    global run_dir
    set final [file join $run_dir $name]
    set tmp   "$final.tmp"
    {*}$writer $tmp
    file rename -force $tmp $final
    puts "sililand: published $final"
}

# ---- Design setup ---------------------------------------------------------
# The design library holds the technology (layers, vias, rules) and refers to
# the standard cells. NDM cell libraries are built from LEF + Liberty with
# Library Manager (lm_shell); point ref_libs at yours.
set ref_libs [list stdcell.ndm]
create_lib alu_top.dlib -technology $here/mini_pdk.tf -ref_libs $ref_libs
read_verilog -top alu_top $here/alu_syn.vg
link_block
read_sdc $here/alu.sdc

# ---- Floorplan ------------------------------------------------------------
# Core area, rows and pins; the power grid usually follows here
# (create_pg_mesh_pattern, set_pg_strategy, compile_pg).
initialize_floorplan -core_utilization 0.6 -core_offset 2
place_pins -self
publish write_def floorplan.def

# ---- Placement ------------------------------------------------------------
# Fusion Compiler can run synthesis and placement together with
# compile_fusion; place_opt is the IC Compiler II step.
place_opt
publish write_def place.def

# ---- Clock tree synthesis -------------------------------------------------
clock_opt
publish write_def cts.def

# ---- Routing --------------------------------------------------------------
route_auto
route_opt
publish write_def route.def

# ---- Stream out ------------------------------------------------------------
# OASIS (or write_gds) for the final slot; a foundry layer map goes with
# -layer_map. Open it again with
#   sililand layout <run>/alu_top.oas --layer-map fixtures/synopsys/mini_pdk.map
publish write_oasis alu_top.oas

# sililand reports the run as done once the shell exits; without this the
# shell would wait for commands at its prompt.
exit
