Multiplex reconfiguration without a restart
===========================================

This fork of ODR-DabMux can move to a changed configuration while it runs, the
way EN 300 401 clause 6.5 describes it, and can take a single service off the
service list and put it back. Upstream ODR-DabMux needs a restart for both,
which interrupts every service of the ensemble.

Moving to a changed configuration
---------------------------------

Edit the configuration file, then ask the multiplexer to read it again:

    # over the remote control (telnet or ZeroMQ)
    set mux reconfigure 1

    # or with a signal
    kill -HUP <pid of odr-dabmux>

`get mux reconfigure` tells how the last one went (`refused: ...` with the
reason when the new file was not usable; the multiplex goes on as it was then).

What may change: services, components and sub-channels may be added, removed
and changed (labels, programme type, bitrate, protection, inputs, user
applications, announcements, linking). What may not: the ensemble id and ECC,
the transmission mode, the FIC scheduler, the outputs and the `general`
section. Those need a restart.

What happens:

1. The new file is read and checked. An error in it leaves everything as it
   is.
2. Every sub-channel whose definition in the file did not change **goes on
   with the same input and at the same place in the multiplex**: its service
   plays through the reconfiguration without a gap. A sub-channel that is new,
   or whose definition changed, gets a place in the capacity that is free
   afterwards. Its input is opened at once, so that it has buffered when the
   new configuration applies (unless its address is still held by the
   sub-channel it replaces: then when that one has left).
   An audio sub-channel that keeps its name but is defined anew (another
   bitrate, protection, codec (DAB+ or DAB) or input) is **handed over**: the old definition stays
   in the frames up to the change, and the new input starts with the frame
   that follows on what the old one still held (it keeps as many frames as the
   old one had waiting, both carry the same sound encoded twice), at the start
   of a DAB+ superframe and without a frame of zeros.
3. For 245 to 249 frames (just under six seconds) the change is announced in the FIC:
   FIG 0/0 carries the change flags and the occurrence change (the lower part
   of the CIF count at which the new configuration applies), and the MCI of
   the new configuration (FIG 0/1, 0/2, 0/3, 0/8) is sent with the C/N flag
   set, beside the current one. When a DAB+ sub-channel is handed over, the
   change falls on the start of one of its superframes (TS 102 563 clause 8).
   One that shrinks in place is handed over 15 frames before the change: its
   new, smaller codewords go out in the capacity units it still has, and the
   FIC tells the new size at the change (EN 300 401 annex D, case e), so that
   what the time interleaver holds of the old ones still goes out.
4. 15 frames before the change, the sub-channels that end (removed, or
   redefined without being handed over) leave the ETI and EDI frames, so that what the time interleaver
   still holds of them is transmitted before their capacity units are used
   anew (ETS 300 799 annex E). The FIC still describes them until the change.
5. At the announced CIF count the new configuration is the current one: the
   frames carry the new sub-channels, the FIC describes the new configuration,
   and the FIG 0/7 Count (when enabled with `reconfig-counter`) has gone up.
   A sub-channel handed over goes on in its new form: no silence, its sound
   may move by about a tenth of a second.

If the new sub-channels do not fit into the gaps that are free, the multiplex
is packed anew in the order of the file. Every sub-channel moves then, and
every service has a gap of about 0.4 s. This is logged.

Receivers and modulators
------------------------

Receivers that follow the standard keep playing a service whose sub-channel
did not change, take new services into their list and drop removed ones
(EN 300 401 clause 6.5, TS 103 461 clause 7.6). Simple receivers may only
notice at their next scan.

A change of the sub-channel organisation changes the stream characterisation
of the ETI/EDI frames, and the modulator has to follow it frame by frame. The
ODR-DabMod in `odr-dabmod/` of this repository does: it keeps the time
interleaver of every sub-channel (by its SubChId) going across the change, so
nothing is lost on a sub-channel that stays (see
`odr-dabmod/doc/RECONFIGURATION.md`). Stock ODR-DabMod 3.2.1 with an EDI input
stops at the first frame of the new configuration ("EDI: MST data length
inconsistent with FIC") and transmits nothing until it is started again.
Measured with stock ODR-DabMod 3.2.1 and an ETI input (ETI with a sub-channel removed, modulated, the
signal decoded again): the modulator follows, receivers stay locked, the
service list is right afterwards, and a service whose sub-channel did not
change loses about 0.3 to 0.5 s of audio at the instant of the change, because
the modulator sets its chain up anew and what its time interleaver held is
gone. Read from the EDI output directly, the same service has no error at all.
A reconfiguration that only touches services (labels, programme type,
`active`, a service added to or taken off a sub-channel that stays) leaves the
frames as they are: nothing happens in the modulator, nothing is heard.

Taking one service off the list
-------------------------------

    set <service uid> active 0
    set <service uid> active 1

or in the configuration file, in the service: `active false`, applied with a
reconfiguration (announced to receivers like every other change).

With `active 0` the service is no longer signalled (FIG 0/2, labels, programme
type, user applications, announcement support). Its sub-channel stays in FIG
0/1 and in the frames: the capacity does not change, the other services are not
touched, the modulator sees no difference. Use it for a station that is silent
for a long time. `active 1` puts it back.
