// ImGui's build settings for the layer (IMGUI_USER_CONFIG): no demo, no ini file of its own, no obsolete names.
#pragma once
#define IMGUI_DISABLE_OBSOLETE_FUNCTIONS
#define IMGUI_DISABLE_DEMO_WINDOWS
#define IMGUI_DISABLE_DEBUG_TOOLS
#ifndef LARP_IMGUI_ASSERTS
#define IM_ASSERT(_EXPR) ((void)0)
#endif
