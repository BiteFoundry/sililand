`include "uart_defs.vh"

module uart_rx (
    input  wire                    clk,
    input  wire                    rst_n,
    input  wire                    rx_serial,
    output wire [`UART_DATA_W-1:0] rx_data,
    output wire                    rx_valid
);
    assign rx_data  = {`UART_DATA_W{rx_serial}};
    assign rx_valid = rst_n & ~rx_serial;
endmodule
