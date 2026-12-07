module rv_alu (
    input  wire [3:0]  alu_op,
    input  wire [31:0] a,
    input  wire [31:0] b,
    output wire [31:0] y
);
    assign y = (alu_op == 4'd0) ? (a + b) :
               (alu_op == 4'd1) ? (a - b) :
               (a & b);
endmodule

module branch_unit (
    input  wire [31:0] pc,
    input  wire [31:0] imm,
    input  wire [31:0] a,
    input  wire [31:0] b,
    output wire        taken,
    output wire [31:0] target
);
    assign taken  = (a == b);
    assign target = pc + imm;
endmodule

module ex_stage (
    input  wire [31:0] pc,
    input  wire [3:0]  alu_op,
    input  wire [31:0] rs1_val,
    input  wire [31:0] rs2_val,
    input  wire [31:0] imm,
    output wire [31:0] alu_y,
    output wire        branch_taken,
    output wire [31:0] branch_target
);
    wire [31:0] operand_b;
    assign operand_b = rs2_val ^ imm;

    rv_alu u_alu (
        .alu_op (alu_op),
        .a      (rs1_val),
        .b      (operand_b),
        .y      (alu_y)
    );

    branch_unit u_branch (
        .pc     (pc),
        .imm    (imm),
        .a      (rs1_val),
        .b      (rs2_val),
        .taken  (branch_taken),
        .target (branch_target)
    );
endmodule
