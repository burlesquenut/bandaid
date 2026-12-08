#pragma once
#include "larp_ui.h"

struct ImFont;
// The menu's fonts and each one's capital height as a part of its size.
// The performance panel's font with letters all as wide, and its capital height as a part of its size.
void larp_menu_mono(ImFont* mono, float mono_cap);
void larp_menu_fonts(ImFont* title, float title_cap, ImFont* tab, float tab_cap, ImFont* body, float body_cap,
                     ImFont* body_bold, float bold_cap, ImFont* badge, float badge_cap);
// Draws the menu (or its closing fade, `menu` NULL) into ImGui's foreground list, at `scale` (0: whole steps of the
// height). False when nothing is shown.
// `keys` NULL: the game's keys.
bool larp_menu_draw(const LarpMenu* menu, const LarpKeys* keys, float width, float height, float scale, float dt);
// What lies at (x, y) in the menu drawn last: LARP_HIT_*, `index` its tab, row or key.
int larp_menu_hit(float x, float y, int* index);
// Draws `panel` into ImGui's background list: the menu's plate, its rectangles, its text in the menu's fonts.
void larp_panel_draw(const LarpPanel* panel);
