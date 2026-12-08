// The settings menu, drawn with Dear ImGui's draw lists (custom widgets, nothing of ImGui's own windows): a title,
// the pages as slanted tabs between the shoulder buttons' caps, the page's options with their values (a switch, or
// the value with its place and arrows), the selected option's description and a line of the keys. Everything
// moves: the menu fades and rises in, the tab's light slides to the page shown, the row's light slides to the
// cursor, the list scrolls, a switch's knob travels, a value chosen slides in from the side it came from.
//
// Sizes are the pixels of a 2560x1440 output (the tabs' as a reference picture of the series' menus measures them),
// scaled with the output's height.
#include "menu.h"

#include <math.h>
#include <string.h>

#include <algorithm>
#include <string>
#include <vector>

#include "imgui_internal.h"

namespace {

// ---- the look ------------------------------------------------------------------------------------------------

constexpr float PANEL_W = 1080, PAD = 32;
constexpr float TITLE_TOP = 26, TITLE_CAP = 26;
constexpr float TAB_GAP_ABOVE = 17, TAB_H = 35, TAB_CAP = 19, TAB_PAD = 16.5f, TAB_GAP = 5.5f, TAB_SLANT = 4;
constexpr float CAP_W = 33, CAP_H = 20, CAP_TO_STRIP = 18, STRIP_FADE = 44;
// No page heading under the tabs (the selected tab names the page): its space is the list's ninth row.
constexpr float LIST_ABOVE = 20;
constexpr float ROW_H = 46, LABEL_IN = 17, LABEL_CAP = 14, VALUE_IN = 18;
constexpr int VISIBLE = 9;
constexpr float ABOUT_ABOVE = 18, ABOUT_CAP = 13, ABOUT_LINE = 24;
constexpr float FOOT_ABOVE = 14, FOOT_H = 40, BOTTOM = 18;

struct Rgb { float r, g, b; };
constexpr Rgb WHITE = {1.0f, 0.985f, 1.0f};
constexpr Rgb LIGHT = {0.98f, 0.98f, 0.98f};
constexpr Rgb DARK = {0.094f, 0.086f, 0.11f};
constexpr Rgb PANEL = {0.047f, 0.04f, 0.07f};
constexpr Rgb ACCENT = {0.573f, 0.824f, 1.0f};
constexpr Rgb ACCENT_DARK = {0.10f, 0.36f, 0.62f};
// The series' settings pink (its volume bars), and a deeper one for over the row's white light.
constexpr Rgb PINK = {252 / 255.0f, 138 / 255.0f, 179 / 255.0f};
constexpr Rgb PINK_DARK = {170 / 255.0f, 44 / 255.0f, 100 / 255.0f};

float g_alpha = 1.0f;  // the whole menu's, as it fades
int g_about_lines = 2;  // the description's rows (the launcher's keys may ask for more)

// Where the menu drawn last put its tabs, rows, arrows and keys, for a mouse (the launcher's): the last one added at
// a point wins.
struct Hit { float x0, y0, x1, y1; int kind, index; };
std::vector<Hit> g_hits;
void hit(float x0, float y0, float x1, float y1, int kind, int index = 0) {
    if (x1 > x0 && y1 > y0) g_hits.push_back({x0, y0, x1, y1, kind, index});
}

ImU32 col(Rgb c, float a) {
    return ImGui::ColorConvertFloat4ToU32(ImVec4(c.r, c.g, c.b, ImClamp(a, 0.0f, 1.0f) * g_alpha));
}
Rgb mix(Rgb a, Rgb b, float t) { return {a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t}; }
float ease_out(float t) { t = ImClamp(t, 0.0f, 1.0f); return 1.0f - (1.0f - t) * (1.0f - t) * (1.0f - t); }
// Follows `target` at `rate` a second (exponential), snapping when close.
void follow(float& v, float target, float rate, float dt) {
    v += (target - v) * (1.0f - expf(-rate * dt));
    if (fabsf(target - v) < 0.05f) v = target;
}

// ---- fonts ---------------------------------------------------------------------------------------------------

struct Face { ImFont* font = nullptr; float cap = 0.7f; };
Face g_title, g_tab, g_body, g_body_bold, g_badge, g_mono;

// Text of `face` whose capitals are about `cap` pixels high, at a whole pixel size (hinting lands on the grid only
// at whole sizes; a size of 17.14 blurs every stem).
float size_for(const Face& f, float cap) { return ImMax(1.0f, IM_ROUND(cap / f.cap)); }
ImVec2 measure(const Face& f, float cap, const char* text) {
    return f.font->CalcTextSizeA(size_for(f, cap), FLT_MAX, 0.0f, text);
}
// Draws `text` with its capitals' top at `y` (not the line's), at `x`.
void text(ImDrawList* dl, const Face& f, float cap, float x, float y, ImU32 c, const char* t, const char* end = nullptr,
          float wrap = 0.0f) {
    const float size = size_for(f, cap);
    ImFontBaked* baked = f.font->GetFontBaked(size);
    const float top = baked ? (baked->Ascent - IM_ROUND(size * f.cap)) : 0.0f;
    dl->AddText(f.font, size, ImVec2(IM_ROUND(x), IM_ROUND(y - top)), c, t, end, wrap);
}

// ---- shapes --------------------------------------------------------------------------------------------------

// A plate: the performance panel's dark (16, 18, 24) laid corner to corner as the series' settings screen lays its
// purple (lightest at the top right, darkest at the foot on the left), a little see-through; square, no rim. The
// menu's and the performance panel's.
constexpr Rgb PLATE_TL = {17 / 255.0f, 19 / 255.0f, 25 / 255.0f}, PLATE_TR = {26 / 255.0f, 29 / 255.0f, 38 / 255.0f};
constexpr Rgb PLATE_BL = {11 / 255.0f, 12 / 255.0f, 17 / 255.0f}, PLATE_BR = {15 / 255.0f, 17 / 255.0f, 22 / 255.0f};
constexpr float PLATE_ALPHA = 0.93f;
void plate(ImDrawList* dl, ImVec2 a, ImVec2 b) {
    dl->AddRectFilledMultiColor(a, b, col(PLATE_TL, PLATE_ALPHA), col(PLATE_TR, PLATE_ALPHA), col(PLATE_BR, PLATE_ALPHA),
                                col(PLATE_BL, PLATE_ALPHA));
}

// A quad with a colour at each corner (a, b, c, d clockwise from the top left).
void quad(ImDrawList* dl, ImVec2 a, ImVec2 b, ImVec2 c, ImVec2 d, ImU32 ca, ImU32 cb, ImU32 cc, ImU32 cd) {
    const ImVec2 uv = dl->_Data->TexUvWhitePixel;
    dl->PrimReserve(6, 4);
    const ImDrawIdx i = (ImDrawIdx)dl->_VtxCurrentIdx;
    dl->PrimWriteIdx(i); dl->PrimWriteIdx((ImDrawIdx)(i + 1)); dl->PrimWriteIdx((ImDrawIdx)(i + 2));
    dl->PrimWriteIdx(i); dl->PrimWriteIdx((ImDrawIdx)(i + 2)); dl->PrimWriteIdx((ImDrawIdx)(i + 3));
    dl->PrimWriteVtx(a, uv, ca); dl->PrimWriteVtx(b, uv, cb); dl->PrimWriteVtx(c, uv, cc); dl->PrimWriteVtx(d, uv, cd);
}

// A slanted tab between x0 and x1 at its foot, its top `slant` to the right; `square_left` / `square_right`
// keep that side upright (the strip's ends).
struct Tab { float x0, x1, y0, y1, slant; bool square_left, square_right; };
void tab_points(const Tab& t, ImVec2 p[4]) {
    p[0] = ImVec2(t.x0 + (t.square_left ? 0 : t.slant), t.y0);
    p[1] = ImVec2(t.x1 + (t.square_right ? 0 : t.slant), t.y0);
    p[2] = ImVec2(t.x1, t.y1);
    p[3] = ImVec2(t.x0, t.y1);
}

// An edge from a to b, `w` wide inward along +y/-y, from colour ca to cb.
void edge(ImDrawList* dl, ImVec2 a, ImVec2 b, float w, ImU32 ca, ImU32 cb, bool vertical) {
    if (vertical) quad(dl, a, ImVec2(a.x + w, a.y), ImVec2(b.x + w, b.y), b, ca, ca, cb, cb);
    else quad(dl, a, b, ImVec2(b.x, b.y + w), ImVec2(a.x, a.y + w), ca, cb, cb, ca);
}

// A key cap of the pad or the keyboard: a white plate with a dark rim and dark letters; `cut` cuts its top right
// (+1) or top left (-1) corner as a shoulder button's (0: none).
float key_cap(ImDrawList* dl, float x, float y_mid, float k, const char* label, int cut, bool measure_only = false) {
    // Whole pixels throughout, so the rim and the letters sit on the grid.
    const float h = IM_ROUND(CAP_H * k), r = IM_ROUND(5.0f * k), rim = ImMax(1.0f, IM_ROUND(2.0f * k)), ch = IM_ROUND(6.0f * k);
    const float cap = 12.5f * k;
    const float w = IM_ROUND(ImMax(CAP_W * k, measure(g_badge, cap, label).x + 11.0f * k));
    if (measure_only) return w;
    x = IM_ROUND(x);
    const float y = IM_ROUND(y_mid - h * 0.5f);
    y_mid = y + h * 0.5f;
    dl->PathClear();
    // Clockwise from the top left, rounding the corners that are not cut.
    if (cut < 0) { dl->PathLineTo(ImVec2(x, y + ch)); dl->PathLineTo(ImVec2(x + ch, y)); }
    else dl->PathArcToFast(ImVec2(x + r, y + r), r, 6, 9);
    if (cut > 0) { dl->PathLineTo(ImVec2(x + w - ch, y)); dl->PathLineTo(ImVec2(x + w, y + ch)); }
    else dl->PathArcToFast(ImVec2(x + w - r, y + r), r, 9, 12);
    dl->PathArcToFast(ImVec2(x + w - r, y + h - r), r, 0, 3);
    dl->PathArcToFast(ImVec2(x + r, y + h - r), r, 3, 6);
    std::vector<ImVec2> pts(dl->_Path.Data, dl->_Path.Data + dl->_Path.Size);
    dl->PathClear();
    dl->AddConvexPolyFilled(pts.data(), (int)pts.size(), col(LIGHT, 1.0f));
    dl->AddPolyline(pts.data(), (int)pts.size(), col(DARK, 1.0f), rim, ImDrawFlags_Closed);
    const ImVec2 s = measure(g_badge, cap, label);
    text(dl, g_badge, cap, x + (w - s.x) * 0.5f, y_mid - cap * 0.5f, col(DARK, 1.0f), label);
    return w;
}

// A chevron pointing left (-1) or right (+1), its middle at (x, y).
void chevron(ImDrawList* dl, float x, float y, float k, int dir, ImU32 c) {
    const float w = 5.5f * k, h = 9.0f * k;
    ImVec2 p[3] = {ImVec2(x - dir * w * 0.5f, y - h), ImVec2(x + dir * w * 0.5f, y), ImVec2(x - dir * w * 0.5f, y + h)};
    dl->AddPolyline(p, 3, c, ImMax(1.2f, 1.7f * k));
}

// Scales the alpha of the vertices from `from` on by where they lie between x0 and x1: faded out over `fade`
// pixels at each end that has `fade_left` / `fade_right`.
void fade_x(ImDrawList* dl, int from, float x0, float x1, float fade, bool fade_left, bool fade_right) {
    for (int i = from; i < dl->VtxBuffer.Size; i++) {
        ImDrawVert& v = dl->VtxBuffer[i];
        float a = 1.0f;
        if (fade_left) a = ImMin(a, ImClamp((v.pos.x - x0) / fade, 0.0f, 1.0f));
        if (fade_right) a = ImMin(a, ImClamp((x1 - v.pos.x) / fade, 0.0f, 1.0f));
        if (a >= 1.0f) continue;
        const ImU32 alpha = (v.col >> IM_COL32_A_SHIFT) & 0xFF;
        v.col = (v.col & ~IM_COL32_A_MASK) | ((ImU32)(alpha * a * a) << IM_COL32_A_SHIFT);
    }
}

// ---- the menu's state between frames -------------------------------------------------------------------------

struct Model {
    std::string title, section, about, effect, note;
    std::vector<std::string> tabs;
    struct Row { std::string label, value; int index, count; uint32_t flags; };
    std::vector<Row> rows;
    int shown = 0, cursor = 0, tone = 0;
    bool editing = false;
};

struct Anim {
    bool any = false;          // a model has been seen
    float open = 0;            // 0 closed .. 1 open
    float tab_x = 0, tab_w = 0;  // the tab light, as offsets in the strip
    float strip_scroll = 0;
    float row_y = 0;           // the row light, rows from the list's top
    float scroll = 0;          // rows scrolled
    int page = -1;
    float page_t = 1;          // 0 .. 1 since the page changed
    int page_dir = 1;
    int cursor = -1;
    std::string value;         // the selected row's value, its place, and when it changed
    int value_index = 0;
    float value_t = 1;
    int value_dir = 1;
    std::vector<float> knobs;  // each switch's knob, 0 off .. 1 on
};

Model g_model;
Anim g_anim;

void copy(const LarpMenu* m) {
    auto s = [](const char* t) { return std::string(t ? t : ""); };
    g_model.title = s(m->title);
    g_model.section = s(m->section);
    g_model.about = s(m->about);
    g_model.effect = s(m->effect);
    g_model.note = s(m->note);
    g_model.tabs.clear();
    for (int i = 0; i < m->tab_count; i++) g_model.tabs.push_back(s(m->tabs[i]));
    g_model.rows.clear();
    for (int i = 0; i < m->row_count; i++) {
        const LarpMenuRow& r = m->rows[i];
        g_model.rows.push_back({s(r.label), s(r.value), r.index, r.count, r.flags});
    }
    g_model.shown = m->tab_shown;
    g_model.cursor = m->cursor;
    g_model.tone = m->effect_tone;
    g_model.editing = m->editing != 0;
}

// ---- drawing -------------------------------------------------------------------------------------------------

float panel_height() {
    return TITLE_TOP + TITLE_CAP + TAB_GAP_ABOVE + TAB_H + LIST_ABOVE + ROW_H * VISIBLE +
           ABOUT_ABOVE + ABOUT_LINE * (g_about_lines + 1) + FOOT_ABOVE + FOOT_H + BOTTOM;
}

void draw_tabs(ImDrawList* dl, float x0, float y, float w, float k, float dt) {
    const Model& m = g_model;
    Anim& a = g_anim;
    const float h = TAB_H * k, slant = TAB_SLANT * k, pad = TAB_PAD * k, gap = TAB_GAP * k;
    const float cap = TAB_CAP * k, mid = y + h * 0.5f;
    // The shoulder buttons' caps at the ends, the strip between them.
    const float lw = key_cap(dl, x0, mid, k, "LB", +1);
    const float rw = key_cap(dl, 0, mid, k, "RB", -1, true);
    hit(x0, y, x0 + lw, y + h, LARP_HIT_PREV_TAB);
    const float sx0 = x0 + lw + CAP_TO_STRIP * k, sx1 = x0 + w - rw - CAP_TO_STRIP * k;
    // Each tab's place in the strip.
    std::vector<float> left, width;
    float run = 0;
    for (const std::string& t : m.tabs) {
        const float tw = measure(g_tab, cap, t.c_str()).x + 2 * pad;
        left.push_back(run);
        width.push_back(tw);
        run += tw + gap;
    }
    const float total = run > 0 ? run - gap : 0;
    // RB just past the last tab, or at the right edge when the strip is full.
    const float rx = ImMin(x0 + w - rw, sx0 + total + slant + CAP_TO_STRIP * k);
    key_cap(dl, rx, mid, k, "RB", -1);
    hit(rx, y, rx + rw, y + h, LARP_HIT_NEXT_TAB);
    const int n = (int)m.tabs.size();
    const int shown = ImClamp(m.shown, 0, ImMax(0, n - 1));
    if (n == 0) return;
    // The strip scrolls to keep the shown tab in it with room beside it.
    const float room = sx1 - sx0;
    float scroll_to = 0;
    if (total > room) {
        const float margin = STRIP_FADE * k + gap;
        scroll_to = ImClamp(a.strip_scroll, left[shown] + width[shown] + margin - room, left[shown] - margin);
        scroll_to = ImClamp(scroll_to, 0.0f, total - room);
    }
    if (!a.any) { a.tab_x = left[shown]; a.tab_w = width[shown]; a.strip_scroll = scroll_to; }
    follow(a.tab_x, left[shown], 16.0f, dt);
    follow(a.tab_w, width[shown], 16.0f, dt);
    follow(a.strip_scroll, scroll_to, 12.0f, dt);
    const float ox = sx0 - a.strip_scroll;
    for (int i = 0; i < n; i++)
        hit(ImMax(ox + left[i], sx0), y, ImMin(ox + left[i] + width[i] + slant, sx1 + slant), y + h, LARP_HIT_TAB, i);
    dl->PushClipRect(ImVec2(sx0, y - 2 * k), ImVec2(sx1 + slant, y + h + 2 * k), true);
    const int from = dl->VtxBuffer.Size;
    const float rim = ImMax(1.0f, 1.5f * k);
    // The tabs' plates and rims: a faint white plate, its rim brightest at the top.
    for (int i = 0; i < n; i++) {
        Tab t = {ox + left[i], ox + left[i] + width[i], y, y + h, slant, false, false};
        ImVec2 p[4];
        tab_points(t, p);
        dl->AddConvexPolyFilled(p, 4, col(WHITE, 0.09f));
        const ImU32 top = col(WHITE, 0.32f), foot = col(WHITE, 0.15f);
        edge(dl, p[0], p[1], rim, top, top, false);
        edge(dl, ImVec2(p[3].x, p[3].y - rim), ImVec2(p[2].x, p[2].y - rim), rim, foot, foot, false);
        quad(dl, p[0], ImVec2(p[0].x + rim, p[0].y), ImVec2(p[3].x + rim, p[3].y), p[3], top, top, foot, foot);
        quad(dl, ImVec2(p[1].x - rim, p[1].y), p[1], p[2], ImVec2(p[2].x - rim, p[2].y), top, top, foot, foot);
    }
    // The light: a white plate that slides to the tab shown.
    {
        Tab t = {ox + a.tab_x, ox + a.tab_x + a.tab_w, y, y + h, slant, false, false};
        ImVec2 p[4];
        tab_points(t, p);
        dl->AddConvexPolyFilled(p, 4, col(LIGHT, 1.0f));
    }
    // The names: white, and dark where the light is under them (cut at the light's edge, halfway up its slant).
    const float lx0 = ox + a.tab_x + slant * 0.5f, lx1 = lx0 + a.tab_w;
    for (int pass = 0; pass < 2; pass++) {
        if (pass == 1) dl->PushClipRect(ImVec2(lx0, y), ImVec2(lx1, y + h), true);
        for (int i = 0; i < n; i++) {
            const float tx0 = ox + left[i], tx1 = tx0 + width[i];
            if (pass == 1 && (tx1 + slant < lx0 || tx0 > lx1)) continue;
            const ImVec2 s = measure(g_tab, cap, m.tabs[i].c_str());
            const float tx = tx0 + (width[i] - s.x) * 0.5f + slant * 0.5f;
            text(dl, g_tab, cap, tx, mid - cap * 0.5f, pass ? col(DARK, 1.0f) : col(WHITE, 0.95f), m.tabs[i].c_str());
        }
        if (pass == 1) dl->PopClipRect();
    }
    dl->PopClipRect();
    fade_x(dl, from, sx0, sx1 + slant, STRIP_FADE * k, a.strip_scroll > 0.5f, total - a.strip_scroll > room + 0.5f);
}

// A switch as the series' menus draw it, at its right edge `x1`, its middle `y`, `on` 0..1 as the knob travels: a
// pill with a white rim over a clear track that fills white as it turns on, and a white round knob with a dark ring.
// Amber when an environment variable fixes it.
void switch_box(ImDrawList* dl, float x1, float y, float k, float on, bool lit, bool fixed) {
    (void)lit;
    const float w = 58 * k, h = 30 * k, r = h * 0.5f, x0 = IM_ROUND(x1 - w), yt = IM_ROUND(y - r);
    const float rim = 2.0f * k, knob = r - 4.0f * k;
    const Rgb ink = fixed ? PINK : WHITE;
    dl->AddRectFilled(ImVec2(x0, yt), ImVec2(x0 + w, yt + h), col(ink, 0.9f * on), r);
    dl->AddRect(ImVec2(x0 + rim * 0.5f, yt + rim * 0.5f), ImVec2(x0 + w - rim * 0.5f, yt + h - rim * 0.5f), col(ink, 0.95f),
                r - rim * 0.5f, rim);
    const ImVec2 c(x0 + r + (w - 2 * r) * on, yt + r);
    dl->AddCircleFilled(c, knob, col(LIGHT, 1.0f), 32);
    dl->AddCircle(c, knob - 1.0f * k, col(DARK, 0.95f), 32, rim);
}

void draw_list(ImDrawList* dl, float x0, float y0, float w, float k, float dt) {
    const Model& m = g_model;
    Anim& a = g_anim;
    const float rh = ROW_H * k, list_h = rh * VISIBLE;
    const float right = x0 + w - 20 * k;  // the rows' right end; the scroll bar beyond it
    const int n = (int)m.rows.size();
    const int cursor = ImClamp(m.cursor, 0, ImMax(0, n - 1));
    // Scroll so the cursor has a row of room above and below it (where there is one).
    float top = a.scroll;
    float want = ImClamp(top, (float)(cursor + 2 - VISIBLE), (float)(cursor - 1));
    want = ImClamp(want, 0.0f, (float)ImMax(0, n - VISIBLE));
    if (a.cursor < 0) { a.scroll = want; a.row_y = (float)cursor; }
    follow(a.scroll, want, 14.0f, dt);
    follow(a.row_y, (float)cursor, 20.0f, dt);
    a.cursor = cursor;
    if ((int)a.knobs.size() != n) a.knobs.assign(n, -1.0f);
    // The page's contents slide in from the side of the page they came from.
    const float slide = (1.0f - ease_out(a.page_t)) * 28.0f * k * a.page_dir;
    const float fade = ease_out(a.page_t);
    const float saved = g_alpha;
    g_alpha *= 0.25f + 0.75f * fade;
    dl->PushClipRect(ImVec2(x0, y0), ImVec2(x0 + w, y0 + list_h + 1), true);
    const float ly = y0 + (a.row_y - a.scroll) * rh;
    // The row light: white at the left, fading toward the right.
    {
        const float mx = x0 + (right - x0) * 0.42f;
        const ImU32 solid = col(LIGHT, 1.0f), clear = col(LIGHT, 0.26f);
        dl->AddRectFilled(ImVec2(x0 + slide, ly), ImVec2(mx + slide, ly + rh), solid);
        dl->AddRectFilledMultiColor(ImVec2(mx + slide, ly), ImVec2(right + slide, ly + rh), solid, clear, clear, solid);
        if (m.editing) dl->AddRectFilled(ImVec2(x0 + slide, ly), ImVec2(x0 + slide + 4 * k, ly + rh), col(PINK, 1.0f));
    }
    const float lcap = LABEL_CAP * k;
    for (int i = 0; i < n; i++) {
        const float ry = y0 + (i - a.scroll) * rh;
        if (ry + rh < y0 - 1 || ry > y0 + list_h + 1) {
            if (i < (int)a.knobs.size()) a.knobs[i] = (m.rows[i].flags & LARP_ROW_ON) ? 1.0f : 0.0f;
            continue;
        }
        const Model::Row& r = m.rows[i];
        const float mid = ry + rh * 0.5f;
        hit(x0, ImMax(ry, y0), right, ImMin(ry + rh, y0 + list_h), LARP_HIT_ROW, i);
        // How much of the light lies on this row (text goes dark under it).
        const float lit = ImClamp(1.0f - fabsf((ly - ry) / rh), 0.0f, 1.0f);
        const bool on_lit = lit > 0.5f;
        const Rgb ink = mix(WHITE, DARK, lit);
        if (i + 1 < n || n < VISIBLE)
            dl->AddRectFilled(ImVec2(x0 + slide, ry + rh - 1), ImVec2(right + slide, ry + rh), col(WHITE, 0.09f));
        float lx = x0 + LABEL_IN * k + slide;
        text(dl, g_body, lcap, lx, mid - lcap * 0.5f, col(ink, 0.92f + 0.08f * lit), r.label.c_str());
        // A change taken at the next start: a small tag after the label.
        if (r.flags & LARP_ROW_LATER) {
            const float tcap = 9.0f * k;
            const char* tag = "NEXT START";
            const ImVec2 ts = measure(g_tab, tcap, tag);
            const float tx = lx + measure(g_body, lcap, r.label.c_str()).x + 12 * k;
            const Rgb tc = mix(PINK, PINK_DARK, lit);
            dl->AddRectFilled(ImVec2(tx, mid - tcap - 2 * k), ImVec2(tx + ts.x + 10 * k, mid + tcap + 2 * k), col(tc, 0.22f));
            text(dl, g_tab, tcap, tx + 5 * k, mid - tcap * 0.5f, col(tc, 0.95f), tag);
        }
        // The value, at the right.
        const float vx1 = right - VALUE_IN * k + slide;
        const bool selected = i == cursor;
        const bool fixed = (r.flags & LARP_ROW_FIXED) != 0;
        const Rgb vink = fixed ? mix(PINK, PINK_DARK, lit) : ink;
        float vt = 1.0f, vdir = 0.0f;
        if (selected) { vt = ease_out(a.value_t); vdir = (float)a.value_dir; }
        const float vshift = (1.0f - vt) * 14.0f * k * vdir;
        const float valpha = 0.35f + 0.65f * vt;
        float value_right;
        if (r.flags & LARP_ROW_SWITCH) {
            float& knob = a.knobs[i];
            const float want_on = (r.flags & LARP_ROW_ON) ? 1.0f : 0.0f;
            if (knob < 0) knob = want_on;
            follow(knob, want_on, 18.0f, dt);
            if (fabsf(knob - want_on) < 0.01f) knob = want_on;
            switch_box(dl, vx1, mid, k, knob, on_lit, fixed);
            value_right = vx1 - 58 * k - 18 * k;
        } else if (r.flags & LARP_ROW_ACTION) {
            // An action: an arrow after its value.
            chevron(dl, vx1 - 4 * k, mid, k, +1, col(ink, 0.9f));
            value_right = vx1 - 22 * k;
        } else {
            // The arrows, the place among the values, the value.
            const bool hot = selected && m.editing;
            const Rgb arrow = hot ? mix(PINK, PINK_DARK, lit) : ink;
            const float nudge = hot ? (1.0f - vt) * 4.0f * k : 0.0f;
            chevron(dl, vx1 - 4 * k + (vdir > 0 ? nudge : 0), mid, k, +1, col(arrow, hot ? 1.0f : 0.8f));
            chevron(dl, vx1 - 34 * k - (vdir < 0 ? nudge : 0), mid, k, -1, col(arrow, hot ? 1.0f : 0.8f));
            const float hy0 = ImMax(ry, y0), hy1 = ImMin(ry + rh, y0 + list_h);
            hit(vx1 - 50 * k, hy0, vx1 - 19 * k, hy1, LARP_HIT_ROW_LEFT, i);
            hit(vx1 - 19 * k, hy0, vx1 + 12 * k, hy1, LARP_HIT_ROW_RIGHT, i);
            char count[32];
            snprintf(count, sizeof count, "%d", r.count);
            char index[32];
            snprintf(index, sizeof index, "%d", r.index);
            float cx = vx1 - 58 * k;
            const float ncap = lcap;
            cx -= measure(g_body, ncap, count).x;
            text(dl, g_body, ncap, cx, mid - ncap * 0.5f, col(ink, 0.95f), count);
            cx -= measure(g_body, ncap, " / ").x;
            text(dl, g_body, ncap, cx, mid - ncap * 0.5f, col(ink, 0.45f), " / ");
            cx -= measure(g_body, ncap, index).x;
            text(dl, g_body, ncap, cx + vshift * 0.3f, mid - ncap * 0.5f, col(ink, 0.95f * valpha), index);
            value_right = cx - 22 * k;
        }
        const ImVec2 vs = measure(g_body, lcap, r.value.c_str());
        const float alpha = (r.flags & LARP_ROW_DEFAULT) ? 0.7f : 0.95f;
        text(dl, g_body, lcap, value_right - vs.x + vshift, mid - lcap * 0.5f, col(vink, alpha * valpha), r.value.c_str());
    }
    dl->PopClipRect();
    g_alpha = saved;
    // The scroll bar, when the list is longer than the rows shown.
    if (n > VISIBLE) {
        const float bx = x0 + w - 6 * k, bw = 4 * k;
        dl->AddRectFilled(ImVec2(bx, y0), ImVec2(bx + bw, y0 + list_h), col(WHITE, 0.16f));
        const float th = list_h * VISIBLE / n, ty = y0 + (list_h - th) * (a.scroll / (float)(n - VISIBLE));
        dl->AddRectFilled(ImVec2(bx, ty), ImVec2(bx + bw, ty + th), col(WHITE, 0.62f));
    }
}

// The keys' line: a cap, then what it does, one pair after another, ending at `x1`.
void draw_hints(ImDrawList* dl, float x1, float mid, float k, const std::vector<std::pair<std::vector<const char*>, const char*>>& hints) {
    const float cap = 12.0f * k, gap = 22 * k, inner = 8 * k, between = 4 * k;
    float total = 0;
    for (auto& h : hints) {
        for (const char* key : h.first) total += key_cap(dl, 0, mid, k, key, 0, true) + between;
        total += inner - between + measure(g_body, cap, h.second).x + gap;
    }
    float x = x1 - (total - gap);
    int index = 0;
    for (auto& h : hints) {
        const float hx0 = x;
        for (const char* key : h.first) x += key_cap(dl, x, mid, k, key, 0) + between;
        x += inner - between;
        text(dl, g_body, cap, x, mid - cap * 0.5f, col(WHITE, 0.62f), h.second);
        x += measure(g_body, cap, h.second).x;
        hit(hx0 - 4 * k, mid - CAP_H * k, x + 4 * k, mid + CAP_H * k, LARP_HIT_HINT, index++);
        x += gap;
    }
}

}  // namespace

void larp_menu_mono(ImFont* mono, float mono_cap) {
    g_mono = {mono, mono_cap};
}

void larp_menu_fonts(ImFont* title, float title_cap, ImFont* tab, float tab_cap, ImFont* body, float body_cap,
                     ImFont* body_bold, float bold_cap, ImFont* badge, float badge_cap) {
    g_title = {title, title_cap};
    g_tab = {tab, tab_cap};
    g_body = {body, body_cap};
    g_body_bold = {body_bold, bold_cap};
    g_badge = {badge, badge_cap};
}

bool larp_menu_draw(const LarpMenu* menu, const LarpKeys* keys, float width, float height, float scale, float dt) {
    Anim& a = g_anim;
    g_hits.clear();
    g_about_lines = keys && keys->about_lines > 0 ? ImMin(keys->about_lines, 8) : 2;
    const bool fill = keys && keys->fill;
    if (menu) {
        // A new page, or a value changed: their animations start over.
        if (a.any && menu->tab_shown != a.page) {
            a.page_dir = menu->tab_shown > a.page ? 1 : -1;
            if (a.page >= 0 && abs(menu->tab_shown - a.page) > 1) a.page_dir = -a.page_dir;  // wrapped around
            a.page_t = 0;
            a.cursor = -1;
            a.knobs.clear();
        }
        a.page = menu->tab_shown;
        copy(menu);
        const Model& m = g_model;
        const int cur = ImClamp(m.cursor, 0, ImMax(0, (int)m.rows.size() - 1));
        const std::string value = m.rows.empty() ? "" : m.rows[cur].value;
        const int index = m.rows.empty() ? 0 : m.rows[cur].index;
        if (a.any && cur == a.cursor && value != a.value) {
            a.value_t = 0;
            a.value_dir = index < a.value_index ? -1 : 1;
        }
        a.value_index = index;
        a.value = value;
    }
    a.open = menu ? ImMin(1.0f, a.open + dt / 0.18f) : ImMax(0.0f, a.open - dt / 0.14f);
    if (a.open <= 0.0f && !menu) {
        a.any = false;
        a.cursor = -1;
        a.page = -1;
        return false;
    }
    a.page_t = ImMin(1.0f, a.page_t + dt / 0.2f);
    a.value_t = ImMin(1.0f, a.value_t + dt / 0.16f);
    const Model& m = g_model;

    // The size: the reference's pixels (it was measured at real size) at the screen's scale, so the menu is as large
    // on the screen whatever the frame's size (a 1080-line frame stretched into a 1440-line window draws it at 3/4);
    // without one, whole steps of the height. Smaller only where it does not fit.
    float k = scale > 0.0f ? scale : ImMax(1.0f, floorf(height / 1440.0f));
    // (The launcher's `fill`: the panel is the whole frame, its content at the scale that fits it.)
    const float room = fill ? 1.0f : 0.94f;
    k = ImMin(k, width * room / PANEL_W);
    k = ImMin(k, height * room / panel_height());
    const float w = fill ? width : PANEL_W * k, h = fill ? height : panel_height() * k;
    const float e = ease_out(a.open);
    g_alpha = e;
    const float x0 = fill ? 0.0f : IM_ROUND((width - w) * 0.5f);
    const float y0 = fill ? 0.0f : IM_ROUND((height - h) * 0.5f + (1.0f - e) * 16.0f * k);
    ImDrawList* dl = ImGui::GetForegroundDrawList();

    plate(dl, ImVec2(x0, y0), ImVec2(x0 + w, y0 + h));

    const float px = x0 + PAD * k, iw = w - 2 * PAD * k;
    float y = y0 + TITLE_TOP * k;
    // The title, and the key that hides the menu at the right.
    text(dl, g_title, TITLE_CAP * k, px, y, col(WHITE, 1.0f), m.title.c_str());
    {
        const float mid = y + TITLE_CAP * k * 0.5f;
        const float cap = 12.0f * k;
        const char* what = keys && keys->corner_text ? keys->corner_text : "Hide";
        const char* key = keys && keys->corner_key ? keys->corner_key : "F10";
        const float tw = measure(g_body, cap, what).x;
        text(dl, g_body, cap, px + iw - tw, mid - cap * 0.5f, col(WHITE, 0.62f), what);
        const float kw = key_cap(dl, 0, mid, k, key, 0, true);
        key_cap(dl, px + iw - tw - 8 * k - kw, mid, k, key, 0);
        hit(px + iw - tw - 8 * k - kw - 4 * k, mid - CAP_H * k, px + iw + 4 * k, mid + CAP_H * k, LARP_HIT_CORNER);
    }
    y += TITLE_CAP * k + TAB_GAP_ABOVE * k;
    draw_tabs(dl, px, y, iw, k, dt);
    y += TAB_H * k + LIST_ABOVE * k;
    draw_list(dl, px, y, iw, k, dt);
    y += ROW_H * VISIBLE * k + ABOUT_ABOVE * k;
    // The selected option: what it does, when a change takes effect, a note.
    {
        const float cap = ABOUT_CAP * k, line = ABOUT_LINE * k;
        dl->AddRectFilled(ImVec2(px, y - ABOUT_ABOVE * k * 0.5f), ImVec2(px + iw, y - ABOUT_ABOVE * k * 0.5f + 1), col(WHITE, 0.10f));
        const float size = size_for(g_body, cap);
        // Two lines of the description at most (or the rows the keys ask for).
        const int lines = g_about_lines;
        const char* t = m.about.c_str();
        const char* end = t + m.about.size();
        for (int l = 0; l < lines && t < end; l++) {
            const char* stop = g_body.font->CalcWordWrapPosition(size, t, end, iw);
            if (stop == t) stop = end;
            const bool last = l == lines - 1 && stop < end;
            std::string part(t, stop);
            if (last) part += "\xE2\x80\xA6";
            text(dl, g_body, cap, px, y + line * l + (line - cap) * 0.5f - cap * 0.25f, col(WHITE, 0.72f), part.c_str());
            t = stop;
            while (t < end && *t == ' ') t++;
        }
        const Rgb tone = m.tone == LARP_TONE_NOW ? ACCENT : m.tone == LARP_TONE_LATER ? PINK : m.tone == LARP_TONE_FIXED ? PINK : WHITE;
        const std::string effect = m.note.empty() ? m.effect : m.effect + "   " + m.note;
        text(dl, g_body, cap, px, y + line * lines + (line - cap) * 0.5f - cap * 0.25f, col(tone, m.tone == LARP_TONE_DIM ? 0.5f : 0.9f), effect.c_str());
    }
    y += ABOUT_LINE * (g_about_lines + 1) * k + FOOT_ABOVE * k;
    // The foot: where the cursor is (as the series' menus count), and the keys.
    {
        const float mid = y + FOOT_H * k * 0.5f, cap = 15.0f * k;
        char at[32], of[32];
        snprintf(at, sizeof at, "%d", m.rows.empty() ? 0 : ImClamp(m.cursor, 0, (int)m.rows.size() - 1) + 1);
        snprintf(of, sizeof of, "  /  %d", (int)m.rows.size());
        text(dl, g_tab, cap, px, mid - cap * 0.5f, col(WHITE, 1.0f), at);
        text(dl, g_tab, cap, px + measure(g_tab, cap, at).x, mid - cap * 0.5f, col(WHITE, 0.45f), of);
        if (keys && keys->hints) {
            std::vector<std::pair<std::vector<const char*>, const char*>> own;
            for (int i = 0; i < keys->hint_count; i++) {
                const LarpHint& h = keys->hints[i];
                std::vector<const char*> caps;
                for (int j = 0; j < ImClamp(h.key_count, 0, 3); j++) caps.push_back(h.keys[j] ? h.keys[j] : "");
                own.push_back({caps, h.text ? h.text : ""});
            }
            draw_hints(dl, px + iw, mid, k, own);
        } else if (m.editing)
            draw_hints(dl, px + iw, mid, k, {{{"\xE2\x86\x90", "\xE2\x86\x92"}, "Choose"}, {{"A", "Enter"}, "Set"}, {{"B", "Esc"}, "Cancel"}});
        else
            draw_hints(dl, px + iw, mid, k, {{{"A", "Enter"}, "Change"}, {{"Y", "R"}, "Reset tab"}, {{"B", "Esc"}, "Back"}, {{"Q", "E"}, "Page"}});
    }
    a.any = true;
    return true;
}

int larp_menu_hit(float x, float y, int* index) {
    for (int i = (int)g_hits.size() - 1; i >= 0; i--) {
        const Hit& h = g_hits[i];
        if (x >= h.x0 && x < h.x1 && y >= h.y0 && y < h.y1) {
            if (index) *index = h.index;
            return h.kind;
        }
    }
    if (index) *index = 0;
    return LARP_HIT_NONE;
}

// ---- the corner panel ----------------------------------------------------------------------------------------

void larp_panel_draw(const LarpPanel* p) {
    if (!p) return;
    ImDrawList* dl = ImGui::GetBackgroundDrawList();
    const float alpha = g_alpha;
    g_alpha = 1.0f;
    plate(dl, ImVec2(p->x0, p->y0), ImVec2(p->x1, p->y1));
    for (int i = 0; i < p->rect_count; i++) {
        const LarpRect& r = p->rects[i];
        dl->AddRectFilled(ImVec2(r.x0, r.y0), ImVec2(r.x1, r.y1), (ImU32)r.rgba);
    }
    float end = p->x0;
    for (int i = 0; i < p->text_count; i++) {
        const LarpText& t = p->texts[i];
        if (!t.text || !*t.text) continue;
        // Body and bold alike in the body face (semibold): the panel's weight.
        const Face& f = t.font == LARP_FONT_MONO && g_mono.font ? g_mono : t.font == LARP_FONT_HEAD ? g_tab : g_body;
        const float w = measure(f, t.cap, t.text).x;
        float x = t.x;
        if (t.align == LARP_ALIGN_RIGHT) x = t.x - w;
        else if (t.align == LARP_ALIGN_AFTER) x = end + t.x;
        text(dl, f, t.cap, x, t.baseline - t.cap, (ImU32)t.rgba, t.text);
        end = x + w;
    }
    g_alpha = alpha;
}
