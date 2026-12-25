# xmip-core-transport-modbus

Modbus TCP transport: the plant floor's protocol for programmable logic controllers, meters and drives, over TCP (Transmission Control Protocol). One application data unit (ADU) is one Stream: its MBAP (Modbus Application Protocol) header names the transaction, the unit and the length, and the protocol data unit (PDU), function code and data, is what Xmip carries, 253 bytes at most. A Receive Location listens as a server and hands each request's PDU up; a Send Location connects as a client, sends one PDU and reads the response. Which registers mean what is a contract's business, not this one's. The origin URI (Uniform Resource Identifier) carries what the header knew: `modbus://peer/unit/1?transaction=7`. A technology of [xmip-core-transport](https://github.com/xmip-io/xmip-core-transport).

## Connections

A Receive Location binds its listener as it is opened
(`Configured::listening`) and keeps the clients' connections open on it
between their requests (`transport::serving::Serving`): each receive takes the
next request from whichever client sends first. A Send Location keeps one
connection per server (`transport::Pool`), request after request, its
transaction numbers going on; it addresses unit 1 unless `unit` names
another.

## Acknowledgement

The client is answered after the whole receive cycle: it waits on its connection for the response to its request. Accepted echoes the function, address and value for single writes or quantity for multiple writes. The automatic listener accepts functions 05, 06, 0F and 10. Reads need an application that supplies register values. Refused answers an exception the client does not send again (MODBUS Application Protocol Specification V1.1b3, section 7): *illegal function* (01) for a sender not identified or not permitted, *illegal data value* (03) for content refused. Failed answers the exception *server device busy* (06), which tells the client to send the request again. A request let go without a verdict shuts its connection (`transport::answer::Answer`), so the client is not left waiting and sends it again. A Send Location fails a send the server answers with an exception: retryable on *acknowledge* (05) or *server device busy* (06), permanent otherwise. Each request arrives whole.

## Security

- **The wire.** Clear on receive and on send: plain TCP, and the listener
  takes no TLS (Transport Layer Security).
- **What it presents.** Nothing: a Modbus request carries no identity, so a
  Modbus Location naming a secret is refused as its node starts.
- **Not spoken yet.** Modbus/TCP Security, the standard's TLS profile with a
  client certificate that carries the client's role (open problem 278).

## The declaration

`src/declaration.rs` declares the settings and the scheme `modbus`, which `Configured` reads; the crate builds with its `declaration` feature alone, as the capability's guide says: [The declaration](https://github.com/xmip-io/xmip-core-transport/blob/main/doc/adding-a-transport.md#the-declaration). The code is built on nothing beyond the capability and the settings, so the default feature adds only the code.

| setting | side | default | what it sets |
| --- | --- | --- | --- |
| `unit` | send | optional | the unit identifier addressed, 0 to 255; unit 1 when unset |
| `timeout` | both | optional | the wait for a connection, and for a peer stopped mid-frame |

## Verification

The included workflow is manual-only and calls the versioned shared workflow at
`xmip-io/.github@v1`.
