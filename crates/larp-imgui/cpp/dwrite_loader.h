#pragma once
#include <stddef.h>
#include <stdint.h>

struct ImFontLoader;

// A font for the DirectWrite loader, given to ImGui as an ImFontConfig's FontData (FontDataOwnedByAtlas false):
// bytes in memory, else a family of the system's fonts; the instance's weight (100..900) and width (percent);
// `hinted` rasterizes the GDI way (stems on whole pixels where the font has hints: sharp small text), `contrast` a
// power (0.2..1) laid on the coverage (light text on a dark ground blends thinner than it is), 1 for none.
struct LarpFontSpec {
    const void* data;
    size_t size;
    const wchar_t* family;
    float weight;
    float width;
    int hinted;
    float contrast;
};

const ImFontLoader* larp_dwrite_loader();
// The font's capital height as a part of the pixel size ImGui gives it (ascent + descent); 0 if it is not there.
float larp_font_cap(const LarpFontSpec* spec);
// An environment variable as Windows holds it (what the process set since it started included, which the C
// runtime's getenv misses); NULL if unset. The text stays valid until the next call from the same thread.
const char* larp_env(const char* name);
