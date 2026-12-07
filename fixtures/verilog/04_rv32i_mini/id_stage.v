module rv_regfile (
    input  wire        clk,
    input  wire        we,
    input  wire [4:0]  rs1,
    input  wire [4:0]  rs2,
    input  wire [4:0]  rd,
    input  wire [31:0] wdata,
    output wire [31:0] rdata1,
    output wire [31:0] rdata2
);
    reg [31:0] xregs [0:31];
    assign rdata1 = (rs1 == 5'd0) ? 32'd0 : xregs[rs1];
    assign rdata2 = (rs2 == 5'd0) ? 32'd0 : xregs[rs2];

    always @(posedge clk) begin
        if (we && rd != 5'd0)
            xregs[rd] <= wdata;
    end
endmodule

module imm_gen (
    input  wire [31:0] instr,
    output wire [31:0] imm_out
);
    assign imm_out = {{20{instr[31]}}, instr[31:20]};
endmodule

module id_stage (
    input  wire        clk,
    input  wire [31:0] instr,
    input  wire        wb_we,
    input  wire [4:0]  wb_rd,
    input  wire [31:0] wb_data,
    output wire [31:0] rs1_val,
    output wire [31:0] rs2_val,
    output wire [31:0] imm,
    output wire [3:0]  alu_op,
    output wire [4:0]  rd_out,
    output wire        mem_we,
    output wire        wb_sel
);
    wire [4:0] rs1;
    wire [4:0] rs2;

    assign rs1    = instr[19:15];
    assign rs2    = instr[24:20];
    assign rd_out = instr[11:7];
    assign alu_op = instr[30:27];
    assign mem_we = instr[5];
    assign wb_sel = instr[4];

    rv_regfile u_regfile (
        .clk    (clk),
        .we     (wb_we),
        .rs1    (rs1),
        .rs2    (rs2),
        .rd     (wb_rd),
        .wdata  (wb_data),
        .rdata1 (rs1_val),
        .rdata2 (rs2_val)
    );

    imm_gen u_imm_gen (
        .instr   (instr),
        .imm_out (imm)
    );
endmodule
