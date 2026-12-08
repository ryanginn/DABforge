# This fork

ODR-DabMod 3.2.1 that follows a **multiplex reconfiguration** (EN 300 401
clause 6.5) in the ETI or EDI it modulates, without starting its modulator
again: a frame with another sub-channel layout (count, start address, size,
protection) is modulated with the new layout from that frame on. The time
interleaver of each sub-channel (known by its SubChId) goes on across the
change as EN 300 401 clause 12 and annex D describe, so a sub-channel that
stays as it was loses nothing, and one whose bitrate, protection or place
changed still sends what it held of its last codewords. A sub-channel that ends
is given out for 15 more CIFs where it was. The stock 3.2.1 with an EDI input
stops at such a frame ("EDI: MST data length inconsistent with FIC").
See [doc/RECONFIGURATION.md](doc/RECONFIGURATION.md). The `python` folder
of upstream (tools for digital predistortion) is left out. Everything else is ODR-DabMod 3.2.1.

# OVERVIEW

ODR-DabMod is a *DAB (Digital Audio Broadcasting)* modulator compliant
to ETSI EN 300 401. It is the continuation of the work started by
the Communications Research Center Canada, and is now pursued in the
[Opendigitalradio project](http://opendigitalradio.org).

ODR-DabMod is part of the ODR-mmbTools tool-set. More information about the
ODR-mmbTools is available in the *guide*, available on the
[Opendigitalradio mmbTools page](http://www.opendigitalradio.org/mmbtools).

## Features

- Reads ETI and EDI, outputs compliant COFDM I/Q
- Supports native DAB sample rate and can also resample to other rates
- Supports all four DAB transmission modes
- Configuration file support, see `doc/example.ini`
- First-class support for the [PrecisionWave DEXTER](https://precisionwave.com/products/dexter) device
- First-class support for [USRP devices](https://www.ettus.com/product) using UHD driver
  - Tested for B200, B100, USRP2, USRP1
  - With WBX daughterboard (where appropriate)
  - Timestamping support required for SFN
  - GPSDO monitoring (both Ettus and [ODR LEA-M8F board](http://www.opendigitalradio.org/lea-m8f-gpsdo))
- Second-class support for devices using [SoapySDR](https://github.com/pothosware/SoapySDR/wiki)
  - Known to work with [LimeSDR board](https://myriadrf.org/projects/limesdr/), the [HackRF](https://greatscottgadgets.com/hackrf/).
- Second-class support for LimeSDR through LimeSuite
- Second-class support for [BladeRF 2.0](https://www.nuand.com/bladerf-2-0-micro/) devices
- Monitoring integration with munin
- A FIR filter for improved spectrum mask
- TII insertion
- Logging: log to file, to syslog
- EDI sources: TCP and UDP, both with and without Protection and Fragmentation Layer.
- ETI sources: ETI-over-TCP, file (Raw, Framed and Streamed)
- A Telnet and ZeroMQ remote-control that can be used to change
  some parameters during runtime and retrieve statistics.
  See `doc/README-RC.md` for more information
- ZeroMQ PUB and REP output, useful for sending IQ to GNURadio flowgraphs.

Development has stalled on the following topics:

- Experimental prototype about digital predistortion for PA linearisation.
  - See `python/dpd/README.md`
- A web GUI for control and supervision of modulator and predistortion engine. See `python/gui/README.md`

The `src/` directory contains the source code of ODR-DabMod.

The `doc/` directory contains the ODR-DabMod documentation, an example
configuration file and a script for munin integration.

The `lib/` directory contains source code of libraries needed to build
ODR-DabMod.

The `python/` directory contains a web-based graphical control interface and
the digital predistortion project.

## Install

[Check the installation instructions.](INSTALL.md)

## License

See the files `LICENCE` and `COPYING`

## Contact

Matthias P. Braendli *matthias [at] mpb [dot] li*

With thanks to other contributors listed in AUTHORS

<http://opendigitalradio.org/>
