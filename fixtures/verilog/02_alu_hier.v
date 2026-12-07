module decoder (
    input  wire [31:0] instr,
    output wire [3:0]  alu_op,
    output wire [4:0]  rs1,
    output wire [4:0]  rs2,
    output wire [4:0]  rd,
    output wire        reg_we
);
    assign alu_op = instr[31:28];
    assign rs1    = instr[27:23];
    assign rs2    = instr[22:18];
    assign rd     = instr[17:13];
    assign reg_we = instr[0];
endmodule

module regfile (
    input  wire        clk,
    input  wire        we,
    input  wire [4:0]  rs1,
    input  wire [4:0]  rs2,
    input  wire [4:0]  rd,
    input  wire [31:0] wdata,
    output wire [31:0] rdata1,
    output wire [31:0] rdata2
);
    reg [31:0] regs [0:31];
    assign rdata1 = regs[rs1];
    assign rdata2 = regs[rs2];

    always @(posedge clk) begin
        if (we)
            regs[rd] <= wdata;
    end
endmodule

module alu_core (
    input  wire [3:0]  op,
    input  wire [31:0] a,
    input  wire [31:0] b,
    output wire [31:0] y,
    output wire        zero
);
    assign y    = (op == 4'd0) ? (a + b) : (a ^ b);
    assign zero = (y == 32'd0);
endmodule

module alu_top (
    input  wire        clk,
    input  wire [31:0] instr,
    output wire [31:0] result_out,
    output wire        zero_flag
);
    wire [3:0]  alu_op;
    wire [4:0]  rs1;
    wire [4:0]  rs2;
    wire [4:0]  rd;
    wire        reg_we;
    wire [31:0] op_a;
    wire [31:0] op_b;
    wire [31:0] alu_result;

    // Positional connection test
    decoder u_dec (
        instr,
        alu_op,
        rs1,
        rs2,
        rd,
        reg_we
    );

    // Named connection with feedback loop from alu_result -> wdata
    regfile u_rf (
        .clk    (clk),
        .we     (reg_we),
        .rs1    (rs1),
        .rs2    (rs2),
        .rd     (rd),
        .wdata  (alu_result),
        .rdata1 (op_a),
        .rdata2 (op_b)
    );

    alu_core u_alu (
        .op   (alu_op),
        .a    (op_a),
        .b    (op_b),
        .y    (alu_result),
        .zero (zero_flag)
    );

    assign result_out = alu_result;
endmodule
