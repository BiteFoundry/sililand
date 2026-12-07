module pc_reg (
    input  wire        clk,
    input  wire        rst_n,
    input  wire [31:0] pc_next,
    output reg  [31:0] pc_out
);
    always @(posedge clk or negedge rst_n) begin
        if (!rst_n)
            pc_out <= 32'd0;
        else
            pc_out <= pc_next;
    end
endmodule

module if_stage (
    input  wire        clk,
    input  wire        rst_n,
    input  wire        branch_taken,
    input  wire [31:0] branch_target,
    output wire [31:0] pc,
    output wire [31:0] pc_plus4
);
    wire [31:0] pc_next;

    assign pc_plus4 = pc + 32'd4;
    assign pc_next  = branch_taken ? branch_target : pc_plus4;

    pc_reg u_pc_reg (
        .clk     (clk),
        .rst_n   (rst_n),
        .pc_next (pc_next),
        .pc_out  (pc)
    );
endmodule
