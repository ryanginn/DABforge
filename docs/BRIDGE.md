# The bridge at a transmitter

A modulator that takes ETI over ZeroMQ (odr-dabmod, EasyDAB) wants a steady stream over a link that
loses nothing. The link to a transmitter site often is not that: a radio link drops packets in
bursts. The bridge sits on a small machine next to the modulator:

```
mux ── EDI over UDP, in fragments (PFT) with Reed-Solomon ──► bridge ── ETI over ZeroMQ (TCP) ──► modulator
       (the link: packets may get lost)                       buffer of a few seconds          short cable
```

- **In**: EDI over UDP, as ODR-DabMux and DABforge send it (`udp://:9000`, a multicast group with
  `udp://@239.1.2.3:9000`), cut into fragments and protected, or plain; or EDI over TCP
  (`tcp://host:9000`). Fragments that got lost are made good from the others as far as the
  protection reaches.
- **Buffer**: a few seconds of the multiplex (3 by default). The frames leave in their order at
  the pace the mux sends them.
- **Out**: ETI over ZeroMQ, the format of ODR-DabMux's `zmq+tcp` output: the modulator connects.
  Every frame keeps its count, its signalling channel and its time stamp, and the messages carry
  ODR's metadata (the time of each frame), so a single-frequency network works through the bridge.

## Running it

```
dabforge-bridge --edi udp://:9000 --zmq 10.0.0.1:9100 --buffer-ms 3000 --status 0.0.0.0:9101
```

or `dabforge bridge` with the same options, or the container: `docker/compose.bridge.yml`. No
config file. The status page (`--status`) shows whether frames arrive, how many Reed-Solomon had
to make good, how many were lost, what waits in the buffer and whether a modulator is connected;
`/status` gives the same as JSON.

EDI over UDP carries no proof of its sender: whoever reaches the port can send datagrams the
bridge cannot tell from those of the mux, and enough of them stop the multiplex. The link belongs
in a tunnel or behind a filter that lets only the mux through. `--from 203.0.113.5` (or
`BRIDGE_FROM`) makes the bridge itself take datagrams from that address only; `--from first` takes
the first sender heard and another one only after that one has been silent for 5 seconds: that is
for a link nobody else reaches, since whoever speaks first is the one taken. The address is the
setting that protects. Without the option datagrams are taken from anyone. A sender that forges
its address passes this too.

## The mux side

In DABforge, an output of the mux:

```toml
[[mux.output]]
kind = "edi_udp"
destination = "transmitter.example:9000"
pft = true
fec = 2                      # fragments of a frame that may get lost and the frame still arrive
```

and `tist = true` on the mux for a single-frequency network. In ODR-DabMux the same is an `edi`
output with `protocol udp`, `enable_pft true` and `fec 2`.

## A single-frequency network

The modulators play each frame at the time its stamp says, plus a fixed delay. That delay (the
time stamp offset of the mux, or the delay set at the modulator) must be longer than the way to
the slowest transmitter: the link, the buffer of the bridge and the buffer of the modulator. Set
it in one place and the same for every transmitter. The clock of the bridge's machine does not
matter: it passes the stamps on and takes its pace from the stream.
