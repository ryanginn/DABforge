# Multiplex reconfiguration

A multiplexer that reconfigures while it runs (EN 300 401 clause 6.5, for
instance the ODR-DabMux of this repository) changes the sub-channels at a CIF
it announced six seconds ahead: from that frame on the ETI or EDI it sends has
another STC (sub-channel count, SubChId, start address, size, protection).

What this ODR-DabMod does with such a frame:

- The EDI input makes the sources of the sub-channels anew for the new layout
  (stock 3.2.1 stopped with "EDI: MST data length inconsistent with FIC"). The
  ETI input already did.
- The modulator does not start again: the main service channel of each CIF is
  made by one block (`MscEncoder` in `src/DabModulator.cpp`) that reads the
  list of sub-channels for every frame. Energy dispersal, convolutional coding
  and puncturing are made anew for a sub-channel whose bitrate or protection
  changed; they hold nothing from one frame to the next.
- The time interleaver of a sub-channel is kept by its SubChId and goes on
  across a change of bitrate, protection or place: bit i of the output of CIF r
  is bit i of the codeword of CIF r - d (d the delay of i modulo 16), or 0 when
  that codeword is shorter (clause 12, annex D). So:
  - a sub-channel that stays as it was, or only moves, loses nothing;
  - one that grows sends all of its last codewords;
  - one that shrinks keeps its old capacity units for as long as a longer
    codeword of the last 15 CIFs still has bits to give out: when the
    multiplexer changes its codewords 15 CIFs before the change, as annex D
    asks (the ODR-DabMux of this repository does), nothing is lost.
- A sub-channel that ends is given out for 15 more CIFs with empty codewords
  where it was, as long as no other sub-channel uses those capacity units.

The log says what happened at each change, for instance
`Multiplex reconfiguration: 5 sub-channels, 4 as they were, 1 changed (their time interleaving goes on), 0 new`.
