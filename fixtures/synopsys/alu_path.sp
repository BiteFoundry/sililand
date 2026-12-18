* alu_path.sp -- one path of alu_top, cut out for a SPICE study
* sililand learning fixture. Copyright (c) 2026 sililand contributors.
* MIT License, see LICENSE. Hand-written, clean-room: the netlist is
* fixtures/synopsys/alu_syn.vg, the parasitics are invented round numbers
* near fixtures/synopsys/alu.spef, and no tool wrote any of it.
*
* The path: u_rf/U5 -> op_a[0] -> u_alu/u_add/0 -> u_alu/U_MUX_0
*   -> u_alu/U5 -> alu_result[0] -> U_OBUF_0 -> result_out[0]
* What to look at: op_a[0] holds 18 of its 26 fF here, while its NAND,
* XOR and AOI loads (4.8 fF of input pins) stay outside the deck;
* alu_result[0] holds 176.5 fF against 185 fF typ; side inputs are sources.

.INCLUDE 'mini_cells.sp'   $ cell subcircuits; listed, never read
.GLOBAL VDD VSS
.PARAM vsup=1.8 cside = 7.5f rwire=42

* ---- the output buffer, defined here so its pins bind by position
.SUBCKT BUF_X1 A Y VDD VSS
MP1 n1 A VDD VDD pch w=0.4u l=0.13u
MN1 n1 A VSS VSS nch w=0.2u l=0.13u
MP2 Y n1 VDD VDD pch w=0.8u l=0.13u
MN2 Y n1 VSS VSS nch w=0.4u l=0.13u
C_int n1 VSS 0.4f
.ENDS BUF_X1

* ---- supplies and side inputs
VDD VDD 0 'vsup'
VSS VSS 0 0
Vrs1 rs1[0] 0 0
Vr0 u_rf/regs[0][0] 0 PWL(0 0 1n 0 1.1n 1.8)
Vr1 u_rf/regs[1][0] 0 0
Vopb op_b[0] 0 0
Vand u_alu/and[0] 0 0
Vop0 alu_op[0] 0 0
Vop1 alu_op[1] 0 0
Vn2 u_alu/n2 0 0

* ---- path cells; all but BUF_X1 come from mini_cells.sp
Xu_rf/U5 u_rf/regs[0][0] u_rf/regs[1][0] rs1[0] u_rf/U5:Y VDD VSS MUX2_X1
X_u_alu/u_add/0 u_alu/u_add/0:A op_b[0] 0 u_alu/sum[0] fa_co_open
+ VDD VSS FA_X1   ; CI tied low, CO left open
Xu_alu/U_MUX_0 u_alu/sum[0] u_alu/and[0] alu_op[0] u_alu/n1 VDD VSS MUX2_X1
Xu_alu/U5 u_alu/n1 u_alu/n2 alu_op[1] u_alu/U5:Y VDD VSS MUX2_X1
XU_OBUF_0 U_OBUF_0:A U_OBUF_0:Y VDD VSS BUF_X1

* ---- op_a[0]: u_rf/U5 to the adder, 72 ohm and 18 fF
R_oa1 u_rf/U5:Y op_a[0]:1 30
R_oa2 op_a[0]:1 u_alu/u_add/0:A rwire
C_oa1 u_rf/U5:Y 0 6f
C_oa2 op_a[0]:1 0 7.5fF
C_oa3 u_alu/u_add/0:A 0
* a comment line inside the element does not end it
+ 4.5e-15

* ---- alu_result[0]: the feedback route, 1120 ohm and 176.5 fF
R_ar1 u_alu/U5:Y alu_result[0]:1 140
R_ar2 alu_result[0]:1 alu_result[0]:2 0.38k
R_ar3 alu_result[0]:2 U_OBUF_0:A 600
C_ar1 u_alu/U5:Y 0 31.5f
C_ar2 alu_result[0]:1 0 48f
C_ar3 alu_result[0]:2 0 0.052p
C_ar4 U_OBUF_0:A 0 39f
Cc_ar alu_result[0]:1 u_alu/n1 6f   $ coupling to the mux net

* ---- the rest of the path and the side inputs
C_sum u_alu/sum[0] 0 3.2f
R_ro U_OBUF_0:Y result_out[0] 25
C_ro result_out[0] 0 22f
C_rs1 rs1[0] 0 cside
C_ob op_b[0] 0 27f

.TRAN 1p 2n
.MEAS TRAN t_path TRIG v(u_rf/regs[0][0]) VAL=0.9 RISE=1
+ TARG v(result_out[0]) VAL=0.9 RISE=1
.END
