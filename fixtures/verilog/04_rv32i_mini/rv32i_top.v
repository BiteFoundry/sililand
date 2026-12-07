module wb_mux (
    input  wire        wb_sel,
    input  wire [31:0] alu_y,
    input  wire [31:0] mem_rdata,
    output wire [31:0] wb_data
);
    assign wb_data = wb_sel ? mem_rdata : alu_y;
endmodule

module cpu_core (
    input  wire        clk,
    input  wire        rst_n,
    input  wire [31:0] imem_rdata,
    input  wire [31:0] dmem_rdata,
    output wire [31:0] imem_addr,
    output wire [31:0] dmem_addr,
    output wire [31:0] dmem_wdata,
    output wire        dmem_we
);
    wire [31:0] pc;
    wire [31:0] pc_plus4;
    wire        branch_taken;
    wire [31:0] branch_target;

    wire [31:0] rs1_val;
    wire [31:0] rs2_val;
    wire [31:0] imm;
    wire [3:0]  alu_op;
    wire [4:0]  rd;
    wire        wb_sel;

    wire [31:0] alu_y;
    wire [31:0] wb_data;

    if_stage u_if (
        .clk           (clk),
        .rst_n         (rst_n),
        .branch_taken  (branch_taken),
        .branch_target (branch_target),
        .pc            (pc),
        .pc_plus4      (pc_plus4)
    );

    id_stage u_id (
        .clk     (clk),
        .instr   (imem_rdata),
        .wb_we   (rst_n),
        .wb_rd   (rd),
        .wb_data (wb_data),
        .rs1_val (rs1_val),
        .rs2_val (rs2_val),
        .imm     (imm),
        .alu_op  (alu_op),
        .rd_out  (rd),
        .mem_we  (dmem_we),
        .wb_sel  (wb_sel)
    );

    ex_stage u_ex (
        .pc            (pc),
        .alu_op        (alu_op),
        .rs1_val       (rs1_val),
        .rs2_val       (rs2_val),
        .imm           (imm),
        .alu_y         (alu_y),
        .branch_taken  (branch_taken),
        .branch_target (branch_target)
    );

    wb_mux u_wb (
        .wb_sel    (wb_sel),
        .alu_y     (alu_y),
        .mem_rdata (dmem_rdata),
        .wb_data   (wb_data)
    );

    assign imem_addr  = pc;
    assign dmem_addr  = alu_y;
    assign dmem_wdata = rs2_val;
endmodule

module rv32i_top (
    input  wire        clk,
    input  wire        rst_n,
    output wire [31:0] debug_pc,
    output wire [31:0] debug_dmem_addr
);
    wire [31:0] imem_addr;
    wire [31:0] imem_rdata;
    wire [31:0] dmem_addr;
    wire [31:0] dmem_wdata;
    wire [31:0] dmem_rdata;
    wire        dmem_we;

    cpu_core u_core (
        .clk        (clk),
        .rst_n      (rst_n),
        .imem_rdata (imem_rdata),
        .dmem_rdata (dmem_rdata),
        .imem_addr  (imem_addr),
        .dmem_addr  (dmem_addr),
        .dmem_wdata (dmem_wdata),
        .dmem_we    (dmem_we)
    );

    // External memory IPs (BlackBox)
    imem_ip u_imem (
        .clk   (clk),
        .addr  (imem_addr),
        .rdata (imem_rdata)
    );

    dmem_ip u_dmem (
        .clk   (clk),
        .we    (dmem_we),
        .addr  (dmem_addr),
        .wdata (dmem_wdata),
        .rdata (dmem_rdata)
    );

    assign debug_pc        = imem_addr;
    assign debug_dmem_addr = dmem_addr;
endmodule
