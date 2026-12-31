// Small C ABI around ymfm. The PMD sequencer owns timing and rhythm.
#include "ymfm_opn.h"
#include <cmath>
#include <new>

namespace {
constexpr unsigned clock_hz = 7987200;
constexpr unsigned native = clock_hz / 48;
constexpr unsigned rate = 44100;
constexpr unsigned taps = 32;
constexpr unsigned phases = 64;

// Windowed sinc low-pass. The fractional delay accounts for the distance
// between a 44.1 kHz frame boundary and the latest native sample.
struct Filter {
    float coeff[phases][taps];
    Filter() {
        constexpr double pi = 3.141592653589793;
        constexpr double cutoff = 18500.0 / native;
        for (unsigned p = 0; p < phases; ++p) {
            double sum = 0;
            for (unsigned i = 0; i < taps; ++i) {
                double t = i - (taps - 1) * 0.5 - double(p) / phases;
                double sinc = t == 0 ? 2 * cutoff : std::sin(2 * pi * cutoff * t) / (pi * t);
                double window = 0.5 - 0.5 * std::cos(2 * pi * i / (taps - 1));
                coeff[p][i] = float(sinc * window);
                sum += coeff[p][i];
            }
            for (float &value : coeff[p]) value /= float(sum);
        }
    }
};

struct Chip : ymfm::ymfm_interface {
    ymfm::ym2608 opna{*this};
    unsigned phase = 0, cursor = 0;
    float history[taps * 2][2]{};
    float dc = 0;
    uint8_t pending[6]{};
    unsigned keys = 0;

    Chip() {
        opna.set_fidelity(ymfm::OPN_FIDELITY_MIN);
        opna.reset();
        write(0x29, 0x80); // enable all six FM channels
        write(7, 0x3f);
    }

    void write(unsigned reg, uint8_t value) {
        unsigned port = (reg >> 8) * 2;
        opna.write(port, reg & 255);
        opna.write(port + 1, value);
    }

    void render(float *out, unsigned frames) {
        static const Filter filter;
        ymfm::ym2608::output_data samples[256];
        while (frames) {
            // Generate just enough to reach the requested tick boundary.
            unsigned n = unsigned((uint64_t(frames) * native - phase + rate - 1) / rate);
            n = std::min(n, 256u);
            // Give key-off one complete FM clock before retriggering.
            if (keys) n = std::min(n, 3u);
            opna.generate(samples, n);
            for (unsigned j = 0; j < keys; ++j) write(0x28, pending[j]);
            keys = 0;
            for (unsigned i = 0; i < n; ++i) {
                const auto &s = samples[i].data;
                // The SSG output is unipolar. Remove its DC component.
                dc += 0.00075f * (s[2] - dc);
                cursor = (cursor + taps - 1) % taps;
                for (unsigned ch = 0; ch < 2; ++ch) {
                    float v = (s[ch] + 0.45f * (s[2] - dc)) / 32768.0f;
                    history[cursor][ch] = history[cursor + taps][ch] = v;
                }
                phase += rate;
                if (phase < native) continue;
                phase -= native;
                const auto &coeff = filter.coeff[phase * phases / rate];
                float left = 0, right = 0;
                for (unsigned k = 0; k < taps; ++k) {
                    left += coeff[k] * history[cursor + k][0];
                    right += coeff[k] * history[cursor + k][1];
                }
                *out++ += left;
                *out++ += right;
                --frames;
            }
        }
    }
};
} // namespace

extern "C" {
Chip *opna_create() noexcept {
    try { return new Chip; } catch (...) { return nullptr; }
}
void opna_destroy(Chip *chip) noexcept { delete chip; }
void opna_write(Chip *chip, uint16_t reg, uint8_t value) noexcept {
    chip->write(reg, value);
}
void opna_key_on(Chip *chip, uint8_t value) noexcept {
    // At most one combined key-on per physical channel per tick.
    uint8_t channel = value & 7;
    for (unsigned i = 0; i < chip->keys; ++i) {
        if ((chip->pending[i] & 7) == channel) {
            chip->pending[i] = value;
            return;
        }
    }
    if (chip->keys < 6) chip->pending[chip->keys++] = value;
}
void opna_render(Chip *chip, float *out, uint32_t frames) noexcept { chip->render(out, frames); }
}
