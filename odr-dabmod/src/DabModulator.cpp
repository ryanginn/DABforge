/*
   Copyright (C) 2007, 2008, 2009, 2010, 2011, 2012
   Her Majesty the Queen in Right of Canada (Communications Research
   Center Canada)

   Copyright (C) 2026
   Matthias P. Braendli, matthias.braendli@mpb.li

    http://opendigitalradio.org
 */
/*
   This file is part of ODR-DabMod.

   ODR-DabMod is free software: you can redistribute it and/or modify
   it under the terms of the GNU General Public License as
   published by the Free Software Foundation, either version 3 of the
   License, or (at your option) any later version.

   ODR-DabMod is distributed in the hope that it will be useful,
   but WITHOUT ANY WARRANTY; without even the implied warranty of
   MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
   GNU General Public License for more details.

   You should have received a copy of the GNU General Public License
   along with ODR-DabMod.  If not, see <http://www.gnu.org/licenses/>.
 */

#include <string>
#include <memory>
#include <vector>
#include <deque>
#include <list>
#include <algorithm>

#include "DabModulator.h"
#include "PcDebug.h"

#include "BlockPartitioner.h"
#include "CicEqualizer.h"
#include "ConvEncoder.h"
#include "DifferentialModulator.h"
#include "FIRFilter.h"
#include "FrameMultiplexer.h"
#include "FrequencyInterleaver.h"
#include "GainControl.h"
#include "GuardIntervalInserter.h"
#include "Log.h"
#include "MemlessPoly.h"
#include "NullSymbol.h"
#include "OfdmGenerator.h"
#include "PhaseReference.h"
#include "PrbsGenerator.h"
#include "PuncturingEncoder.h"
#include "QpskSymbolMapper.h"
#include "RemoteControl.h"
#include "Resampler.h"
#include "SignalMultiplexer.h"
#include "TII.h"
#include "TimeInterleaver.h"

using namespace std;

namespace {

/* The time interleaver of one sub-channel as EN 300 401 clause 12 defines it, also across a
 * multiplex reconfiguration: bit i of the output of CIF r is bit i of the codeword of CIF r - d,
 * d the delay of i modulo 16, or 0 when that codeword is shorter. The codewords may change their
 * length from one CIF to the next (another bitrate or protection), the output its length (the
 * capacity units of the sub-channel in that CIF): what the codewords of the last 15 CIFs still
 * have to give out goes on (EN 300 401 annex D). */
class SpecTimeInterleaver
{
    public:
        SpecTimeInterleaver() : m_history(16) {}

        void process(std::vector<uint8_t>&& codeword, uint8_t *out, size_t out_len)
        {
            m_history.pop_back();
            m_history.push_front(std::move(codeword));
            static const int even[8] = {0, 8, 4, 12, 2, 10, 6, 14};
            static const int odd[8] = {1, 9, 5, 13, 3, 11, 7, 15};
            for (size_t j = 0; j < out_len; j++) {
                const int *d = (j & 1) ? odd : even;
                uint8_t b = 0;
                for (int k = 0; k < 8; k++) {
                    const auto& h = m_history[d[k]];
                    if (j < h.size()) {
                        b |= h[j] & (0x80 >> k);
                    }
                }
                out[j] = b;
            }
        }

        /* Bytes the next output needs: the codeword that comes, or a longer one of the last
         * 15 CIFs that still has bits to give out (a sub-channel that shrank keeps its old
         * capacity units until they are out, EN 300 401 annex D case e) */
        size_t needs(size_t len) const
        {
            for (size_t i = 0; i < 15; i++) {
                len = std::max(len, m_history[i].size());
            }
            return len;
        }

        /* Whether a codeword of the last 15 CIFs still has bits to give out */
        bool holds_bits() const
        {
            for (size_t i = 0; i < 15; i++) {
                if (not m_history[i].empty()) {
                    return true;
                }
            }
            return false;
        }

    private:
        std::deque<std::vector<uint8_t> > m_history;
};

/* The main service channel of one CIF: each sub-channel through energy dispersal, convolutional
 * coding, puncturing and time interleaving, written at its start address over the PRBS padding.
 *
 * The sub-channel list is read for every frame, so a multiplex reconfiguration (EN 300 401
 * clause 6.5) goes on without a new modulator. A sub-channel is known by its SubChId: when its
 * bitrate, protection or place change, its time interleaver goes on (annex D), so that what it
 * held of the old codewords still goes out. One that ends is given out for 15 more CIFs with
 * empty codewords where it was, as long as no other sub-channel uses those capacity units. */
class MscEncoder : public ModInput
{
    public:
        explicit MscEncoder(const EtiSource& etiSource) :
            m_etiSource(etiSource),
            m_padding(864 * 8, 0x110) {}

        const char* name() override { return "MscEncoder"; }

        int process(Buffer* dataOut) override
        {
            const auto subchannels = m_etiSource.getSubchannels();
            if (subchannels != m_sources) {
                new_layout(subchannels);
            }

            std::vector<Buffer*> none;
            std::vector<Buffer*> out{dataOut};
            m_padding.process(none, out);
            uint8_t *cif = reinterpret_cast<uint8_t*>(dataOut->getData());
            const size_t cif_len = dataOut->getLength();

            for (size_t i = 0; i < subchannels.size(); i++) {
                auto& c = *m_chains[i];
                const auto& s = *subchannels[i];
                subchannels[i]->process(&c.data);
                std::vector<Buffer*> prbs_in{&c.data};
                std::vector<Buffer*> prbs_out{&c.dispersed};
                c.prbs->process(prbs_in, prbs_out);
                static_cast<ModCodec&>(*c.conv).process(&c.dispersed, &c.coded);
                static_cast<ModCodec&>(*c.punc).process(&c.coded, &c.punctured);

                const size_t offset = s.startAddress() * 8;
                const size_t len = s.framesizeCu() * 8;
                const size_t out_len = c.interleaver->needs(len);
                if (c.punctured.getLength() != len or offset + out_len > cif_len) {
                    throw std::runtime_error("MscEncoder: sub-channel does not fit in the CIF");
                }
                const uint8_t *p = reinterpret_cast<const uint8_t*>(c.punctured.getData());
                c.interleaver->process(std::vector<uint8_t>(p, p + len), cif + offset, out_len);
            }

            for (auto it = m_ending.begin(); it != m_ending.end();) {
                const bool free = std::none_of(subchannels.begin(), subchannels.end(),
                        [&](const std::shared_ptr<SubchannelSource>& s) {
                            return s->startAddress() < it->start_cu + it->size_cu and
                                it->start_cu < s->startAddress() + s->framesizeCu(); });
                if (free and it->start_cu * 8 + it->size_cu * 8 <= cif_len) {
                    it->interleaver->process({}, cif + it->start_cu * 8, it->size_cu * 8);
                }
                if (not free or not it->interleaver->holds_bits()) {
                    it = m_ending.erase(it);
                }
                else {
                    ++it;
                }
            }

            return dataOut->getLength();
        }

    private:
        struct Chain {
            int scid;
            size_t framesize;
            size_t framesize_cu;
            size_t protection;
            size_t start_cu;
            std::shared_ptr<PrbsGenerator> prbs;
            std::shared_ptr<ConvEncoder> conv;
            std::shared_ptr<PuncturingEncoder> punc;
            std::shared_ptr<SpecTimeInterleaver> interleaver;
            Buffer data, dispersed, coded, punctured;
        };

        struct Ending {
            size_t start_cu;
            size_t size_cu;
            std::shared_ptr<SpecTimeInterleaver> interleaver;
        };

        static std::shared_ptr<Chain> make_chain(const SubchannelSource& s,
                std::shared_ptr<SpecTimeInterleaver> interleaver)
        {
            auto c = std::make_shared<Chain>();
            c->scid = s.subchannelId();
            c->framesize = s.framesize();
            c->framesize_cu = s.framesizeCu();
            c->protection = s.protection();
            c->start_cu = s.startAddress();
            c->prbs = std::make_shared<PrbsGenerator>(s.framesize(), 0x110);
            c->conv = std::make_shared<ConvEncoder>(s.framesize());
            c->punc = std::make_shared<PuncturingEncoder>(s.framesizeCu());
            for (const auto& rule : s.get_rules()) {
                c->punc->append_rule(rule);
            }
            c->punc->append_tail_rule(PuncturingRule(3, 0xcccccc));
            c->interleaver = interleaver ? interleaver : std::make_shared<SpecTimeInterleaver>();
            return c;
        }

        void new_layout(const std::vector<std::shared_ptr<SubchannelSource> >& subchannels)
        {
            std::vector<std::shared_ptr<Chain> > chains;
            std::vector<bool> taken(m_chains.size(), false);
            size_t kept = 0, changed = 0;
            for (size_t i = 0; i < subchannels.size(); i++) {
                const auto& s = *subchannels[i];
                /* The same sub-channel: by its SubChId, or where that is not known by its
                 * place in the list */
                size_t j = m_chains.size();
                for (size_t k = 0; k < m_chains.size(); k++) {
                    const bool same = s.subchannelId() >= 0 ?
                        m_chains[k]->scid == s.subchannelId() :
                        (m_chains[k]->scid < 0 and k == i);
                    if (not taken[k] and same) {
                        j = k;
                        break;
                    }
                }
                if (j == m_chains.size()) {
                    chains.push_back(make_chain(s, nullptr));
                    continue;
                }
                taken[j] = true;
                const auto& old = m_chains[j];
                if (old->framesize == s.framesize() and old->framesize_cu == s.framesizeCu() and
                        old->protection == s.protection()) {
                    old->start_cu = s.startAddress();
                    chains.push_back(old);
                    kept++;
                }
                else {
                    chains.push_back(make_chain(s, old->interleaver));
                    changed++;
                }
            }
            for (size_t k = 0; k < m_chains.size(); k++) {
                if (not taken[k]) {
                    m_ending.push_back({m_chains[k]->start_cu, m_chains[k]->framesize_cu, m_chains[k]->interleaver});
                }
            }

            if (not m_sources.empty()) {
                etiLog.level(info) << "Multiplex reconfiguration: " << subchannels.size() <<
                    " sub-channels, " << kept << " as they were, " << changed <<
                    " changed (their time interleaving goes on), " <<
                    (subchannels.size() - kept - changed) << " new";
            }
            m_chains = std::move(chains);
            m_sources = subchannels;
        }

        const EtiSource& m_etiSource;
        PrbsGenerator m_padding;
        std::vector<std::shared_ptr<SubchannelSource> > m_sources;
        std::vector<std::shared_ptr<Chain> > m_chains;
        std::list<Ending> m_ending;
};

} // namespace

DabModulator::DabModulator(EtiSource& etiSource,
                           std::shared_ptr<FicSource> ficSource,
                           mod_settings_t& settings,
                           const std::string& format) :
    ModInput(),
    RemoteControllable("modulator"),
    m_settings(settings),
    m_format(format),
    m_etiSource(etiSource),
    m_ficSource(ficSource),
    m_flowgraph()
{
    PDEBUG("DabModulator::DabModulator() @ %p\n", this);

    RC_ADD_PARAMETER(rate, "(Read-only) IQ output samplerate");
    RC_ADD_PARAMETER(num_clipped_samples, "(Read-only) Number of samples clipped in last frame during format conversion");

    setMode(m_settings.dabMode);
}


void DabModulator::setMode(unsigned mode)
{
    switch (mode) {
    case 1:
        m_nbSymbols = 76;
        m_nbCarriers = 1536;
        m_spacing = 2048;
        m_nullSize = 2656;
        m_symSize = 2552;
        m_ficSizeOut = 288;
        break;
    case 2:
        m_nbSymbols = 76;
        m_nbCarriers = 384;
        m_spacing = 512;
        m_nullSize = 664;
        m_symSize = 638;
        m_ficSizeOut = 288;
        break;
    case 3:
        m_nbSymbols = 153;
        m_nbCarriers = 192;
        m_spacing = 256;
        m_nullSize = 345;
        m_symSize = 319;
        m_ficSizeOut = 384;
        break;
    case 4:
        m_nbSymbols = 76;
        m_nbCarriers = 768;
        m_spacing = 1024;
        m_nullSize = 1328;
        m_symSize = 1276;
        m_ficSizeOut = 288;
        break;
    default:
        throw std::runtime_error("DabModulator::setMode invalid mode");
    }
}


int DabModulator::process(Buffer* dataOut)
{
    using namespace std;

    PDEBUG("DabModulator::process(dataOut: %p)\n", dataOut);

    if (not m_flowgraph) {
        etiLog.level(debug) << "Setting up DabModulator...";
        const unsigned mode = m_settings.dabMode;
        setMode(mode);

        m_flowgraph = make_shared<Flowgraph>(m_settings.showProcessTime);
        ////////////////////////////////////////////////////////////////
        // CIF data initialisation
        ////////////////////////////////////////////////////////////////
        auto cifMsc = make_shared<MscEncoder>(m_etiSource);
        auto cifPart = make_shared<BlockPartitioner>(mode);

        const bool fixedPoint = m_settings.fftEngine != FFTEngine::FFTW;
        auto cifMap = make_shared<QpskSymbolMapper>(m_nbCarriers, fixedPoint);
        auto cifRef = make_shared<PhaseReference>(mode, fixedPoint);
        auto cifFreq = make_shared<FrequencyInterleaver>(mode, fixedPoint);
        auto cifDiff = make_shared<DifferentialModulator>(m_nbCarriers, fixedPoint, m_settings.diffModNeon);
        rcs.enrol(cifDiff.get());

        auto cifNull = make_shared<NullSymbol>(m_nbCarriers,
                fixedPoint ? sizeof(complexfix) : sizeof(complexf));
        auto cifSig = make_shared<SignalMultiplexer>();

        // TODO this needs a review
        bool useCicEq = false;
        unsigned cic_ratio = 1;
        if (m_settings.clockRate) {
            cic_ratio = m_settings.clockRate / m_settings.outputRate;
            cic_ratio /= 4; // FPGA DUC
            if (m_settings.clockRate == 400000000) { // USRP2
                if (cic_ratio & 1) { // odd
                    useCicEq = true;
                } // even, no filter
            }
            else {
                useCicEq = true;
            }
        }

        shared_ptr<CicEqualizer> cifCicEq;
        if (useCicEq) {
            cifCicEq = make_shared<CicEqualizer>(
                m_nbCarriers,
                (float)m_spacing * (float)m_settings.outputRate / 2048000.0f,
                cic_ratio);
        }

        shared_ptr<TII> tii;
        shared_ptr<PhaseReference> tiiRef;
        try {
            tii = make_shared<TII>(
                    m_settings.dabMode,
                    m_settings.tiiConfig,
                    fixedPoint);
            rcs.enrol(tii.get());
            tiiRef = make_shared<PhaseReference>(mode, fixedPoint);
        }
        catch (const TIIError& e) {
            etiLog.level(error) << "Could not initialise TII: " << e.what();
        }

        shared_ptr<ModPlugin> cifOfdm;

        switch (m_settings.fftEngine) {
            case FFTEngine::FFTW:
                {
                    auto ofdm = make_shared<OfdmGeneratorCF32>(
                            (1 + m_nbSymbols),
                            m_nbCarriers,
                            m_spacing,
                            m_settings.enableCfr,
                            m_settings.cfrClip,
                            m_settings.cfrErrorClip);
                    rcs.enrol(ofdm.get());
                    cifOfdm = ofdm;
                }
                break;
            case FFTEngine::KISS:
                cifOfdm = make_shared<OfdmGeneratorFixed>(
                        (1 + m_nbSymbols),
                        m_nbCarriers,
                        m_spacing);
                break;
            case FFTEngine::DEXTER:
#if defined(HAVE_DEXTER)
                cifOfdm = make_shared<OfdmGeneratorDEXTER>(
                        (1 + m_nbSymbols),
                        m_nbCarriers,
                        m_spacing);
#else
                throw std::runtime_error("Cannot use DEXTER fft engine without --enable-dexter");
#endif
                break;
        }

        shared_ptr<GainControl> cifGain;

        if (not fixedPoint) {
            cifGain = make_shared<GainControl>(
                    m_spacing,
                    m_settings.gainMode,
                    m_settings.digitalgain,
                    m_settings.normalise,
                    m_settings.gainmodeVariance);

            rcs.enrol(cifGain.get());
        }

        auto cifGuard = make_shared<GuardIntervalInserter>(
                m_nbSymbols, m_spacing, m_nullSize, m_symSize,
                m_settings.ofdmWindowOverlap, m_settings.fftEngine);
        rcs.enrol(cifGuard.get());

        shared_ptr<FIRFilter> cifFilter;
        if (not m_settings.filterTapsFilename.empty()) {
            if (fixedPoint) throw std::runtime_error("fixed point doesn't support fir filter");

            cifFilter = make_shared<FIRFilter>(m_settings.filterTapsFilename);
            rcs.enrol(cifFilter.get());
        }

        shared_ptr<MemlessPoly> cifPoly;
        if (not m_settings.polyCoefFilename.empty()) {
            if (fixedPoint) throw std::runtime_error("fixed point doesn't support predistortion");

            cifPoly = make_shared<MemlessPoly>(m_settings.polyCoefFilename,
                                               m_settings.polyNumThreads);
            rcs.enrol(cifPoly.get());
        }

        shared_ptr<Resampler> cifRes;
        if (m_settings.outputRate != 2048000) {
            if (fixedPoint) throw std::runtime_error("fixed point doesn't support resampler");

            cifRes = make_shared<Resampler>(
                    2048000,
                    m_settings.outputRate,
                    m_spacing);
        }

        if (m_settings.fftEngine == FFTEngine::FFTW and not m_format.empty()) {
            m_formatConverter = make_shared<FormatConverter>(false, m_format);
        }
        else if (m_settings.fftEngine == FFTEngine::DEXTER) {
            m_formatConverter = make_shared<FormatConverter>(true, m_format);
        }
        // KISS is already in s16

        m_output = make_shared<OutputMemory>(dataOut);


        ////////////////////////////////////////////////////////////////
        // Processing FIC
        ////////////////////////////////////////////////////////////////
        size_t ficSizeIn = m_ficSource->getFramesize();

        PDEBUG("FIC:\n");
        PDEBUG(" Framesize: %zu\n", m_ficSource->getFramesize());

        auto ficPrbs = make_shared<PrbsGenerator>(ficSizeIn, 0x110);
        auto ficConv = make_shared<ConvEncoder>(ficSizeIn);
        auto ficPunc = make_shared<PuncturingEncoder>();
        for (const auto &rule : m_ficSource->get_rules()) {
            PDEBUG(" Adding rule:\n");
            PDEBUG("  Length: %zu\n", rule.length());
            PDEBUG("  Pattern: 0x%x\n", rule.pattern());
            ficPunc->append_rule(rule);
        }
        PDEBUG(" Adding tail\n");
        ficPunc->append_tail_rule(PuncturingRule(3, 0xcccccc));

        m_flowgraph->connect(m_ficSource, ficPrbs);
        m_flowgraph->connect(ficPrbs, ficConv);
        m_flowgraph->connect(ficConv, ficPunc);
        m_flowgraph->connect(ficPunc, cifPart);

        ////////////////////////////////////////////////////////////////
        // Sub-channels: MscEncoder follows the sub-channel list frame by frame
        ////////////////////////////////////////////////////////////////
        m_flowgraph->connect(cifMsc, cifPart);
        m_flowgraph->connect(cifPart, cifMap);
        m_flowgraph->connect(cifMap, cifFreq);
        m_flowgraph->connect(cifRef, cifDiff);
        m_flowgraph->connect(cifFreq, cifDiff);
        m_flowgraph->connect(cifNull, cifSig);
        m_flowgraph->connect(cifDiff, cifSig);
        if (tii) {
            m_flowgraph->connect(tiiRef, tii);
            m_flowgraph->connect(tii, cifSig);
        }

        shared_ptr<ModPlugin> prev_plugin = static_pointer_cast<ModPlugin>(cifSig);
        const std::vector<shared_ptr<ModPlugin> > plugins({
                static_pointer_cast<ModPlugin>(cifCicEq),
                static_pointer_cast<ModPlugin>(cifOfdm),
                static_pointer_cast<ModPlugin>(cifGain),
                static_pointer_cast<ModPlugin>(cifGuard),
                // optional blocks
                static_pointer_cast<ModPlugin>(cifFilter),
                static_pointer_cast<ModPlugin>(cifRes),
                static_pointer_cast<ModPlugin>(cifPoly),
                static_pointer_cast<ModPlugin>(m_formatConverter),
                // mandatory block
                static_pointer_cast<ModPlugin>(m_output),
                });

        for (auto& p : plugins) {
            if (p) {
                m_flowgraph->connect(prev_plugin, p);
                prev_plugin = p;
            }
        }
        etiLog.level(debug) << "DabModulator set up.";
    }

    return m_flowgraph->run();
}

meta_vec_t DabModulator::process_metadata(const meta_vec_t& metadataIn)
{
    if (m_output) {
        return m_output->get_latest_metadata();
    }

    return {};
}


void DabModulator::set_parameter(const string& parameter, const string& value)
{
    if (parameter == "rate") {
        throw ParameterError("Parameter 'rate' is read-only");
    }
    else if (parameter == "num_clipped_samples") {
        throw ParameterError("Parameter 'num_clipped_samples' is read-only");
    }
    else {
        stringstream ss;
        ss << "Parameter '" << parameter <<
            "' is not exported by controllable " << get_rc_name();
        throw ParameterError(ss.str());
    }
}

const string DabModulator::get_parameter(const string& parameter) const
{
    stringstream ss;
    if (parameter == "rate") {
        ss << m_settings.outputRate;
    }
    else if (parameter == "num_clipped_samples") {
        if (m_formatConverter) {
            ss << m_formatConverter->get_num_clipped_samples();
        }
        else {
            ss << "Parameter '" << parameter <<
                "' is not available when no format conversion is done.";
            throw ParameterError(ss.str());
        }
    }
    else {
        ss << "Parameter '" << parameter <<
            "' is not exported by controllable " << get_rc_name();
        throw ParameterError(ss.str());
    }
    return ss.str();
}

const json::map_t DabModulator::get_all_values() const
{
    json::map_t map;
    map["rate"] = m_settings.outputRate;
    map["num_clipped_samples"] = m_formatConverter ? m_formatConverter->get_num_clipped_samples() : 0;
    return map;
}
