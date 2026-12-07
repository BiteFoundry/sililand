`include "uart_defs.vh"

module uart_top (
    input  wire                      clk,
    input  wire                      rst_n,
    input  wire [`UART_DATA_W-1:0]   host_wdata,
    input  wire                      host_we,
    input  wire                      rx_pin,
    output wire                      tx_pin,
    output wire [`UART_DATA_W-1:0]   host_rdata,
    output wire [`UART_STATUS_W-1:0] status
);
    wire [`UART_DATA_W-1:0] fifo_dout;
    wire                    fifo_valid;
    wire                    tx_ready;
    wire                    rx_valid;
    wire                    fifo_full;
    wire                    fifo_empty;

    // External IP (intentionally undefined -> BlackBox)
    fifo_async_ip u_tx_fifo (
        .clk    (clk),
        .rst_n  (rst_n),
        .din    (host_wdata),
        .wr_en  (host_we),
        .rd_en  (tx_ready),
        .dout   (fifo_dout),
        .valid  (fifo_valid),
        .full   (fifo_full),
        .empty  (fifo_empty)
    );

    uart_tx u_tx (
        .clk       (clk),
        .rst_n     (rst_n),
        .tx_data   (fifo_dout),
        .tx_valid  (fifo_valid),
        .tx_ready  (tx_ready),
        .tx_serial (tx_pin)
    );

    uart_rx u_rx (
        .clk       (clk),
        .rst_n     (rst_n),
        .rx_serial (rx_pin),
        .rx_data   (host_rdata),
        .rx_valid  (rx_valid)
    );

`ifdef USE_PARITY
    wire parity_ok;
    parity_chk_ip u_parity (
        .data (host_rdata),
        .ok   (parity_ok)
    );
    assign status = {parity_ok, rx_valid, fifo_full, fifo_empty};
`else
    assign status = {tx_ready, rx_valid, fifo_full, fifo_empty};
`endif
endmodule
