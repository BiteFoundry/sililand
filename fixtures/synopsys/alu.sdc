# alu.sdc -- static timing constraints for alu_top
# (fixtures/synopsys/alu_syn.vg); fixtures/synopsys/alu_timing.rpt reports
# the paths these constraints time.
#
# sililand learning fixture. Copyright (c) 2026 sililand contributors.
# MIT License, see LICENSE. Times are in ns, as in mini_stdcell.lib.

# 2.0 ns system clock on the clk port.
create_clock -name clk -period 2.0 -waveform {0.0 1.0} [get_ports clk]

# Teaching example of a derived clock: the zero_flag driver as a
# divide-by-2 strobe. No reported path uses it.
create_generated_clock -name clk_div2 -source [get_ports clk] \
    -master_clock clk -divide_by 2 [get_pins u_alu/U7/Y]

# Instruction word arrives 0.20 ns after clk (0.05 ns at the earliest).
set_input_delay -clock clk -max 0.20 [get_ports {instr[*]}]
set_input_delay -clock clk -min 0.05 [get_ports {instr[*]}]

# The result must be ready 0.18 ns before the next edge; the capturing
# device's hold is negative, so the min output delay is too.
set_output_delay -clock clk -max 0.18 [get_ports {result_out[*]}]
set_output_delay -clock clk -min -0.05 [get_ports {result_out[*]}]

# instr[0] (write enable) is quasi-static while registers update.
set_false_path -from [get_ports {instr[0]}] -through [get_nets reg_we] \
    -to [get_cells {u_rf/U_REG_0 u_rf/U_REG_1}]
set_false_path -from [get_clocks clk] -to [get_clocks clk_div2]

# Register-select (rs1) to result is a two-cycle path.
set_multicycle_path 2 -setup -from [get_ports {instr[23]}] -to [get_ports {result_out[0]}]
set_multicycle_path 1 -hold -from [get_ports {instr[23]}] -to [get_ports {result_out[0]}]
