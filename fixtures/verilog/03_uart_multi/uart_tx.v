`include "uart_defs.vh"

// Non-ANSI port style test
module uart_tx (clk, rst_n, tx_data, tx_valid, tx_ready, tx_serial);
    input  wire                      clk;
    input  wire                      rst_n;
    input  wire [`UART_DATA_W-1:0]   tx_data;
    input  wire                      tx_valid;
    output wire                      tx_ready;
    output wire                      tx_serial;

    assign tx_ready  = rst_n;
    assign tx_serial = tx_valid ? tx_data[0] : 1'b1;
endmodule
