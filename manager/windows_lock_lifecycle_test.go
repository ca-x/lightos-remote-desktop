package main

import (
	"strings"
	"testing"
)

func TestWindowsAccessAction(t *testing.T) {
	for _, tc := range []struct {
		name, platform, reason, want                    string
		installed, canStart, paired, driverScope, stale bool
	}{
		{"new enrollment", "win32", "ready", "access", true, true, false, false, false},
		{"missing driver does not invalidate access", "win32", "ready", "", true, true, true, false, false},
		{"upgrade retains permission", "win32", "ready", "refresh", true, true, true, true, true},
		{"current protected service", "win32", "ready", "", true, true, true, true, false},
		{"locked machine", "win32", "lock_screen_ready", "", true, true, true, true, true},
		{"protected desktop", "win32", "windows_protected_desktop", "", true, true, true, true, true},
		{"desktop unavailable", "win32", "ready", "", true, false, true, true, true},
		{"runtime not installed", "win32", "ready", "", false, true, true, true, true},
		{"other platform", "darwin", "ready", "", true, true, true, true, true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			const id = "test-windows-device"
			record := hostRecord{owner: "test-account", registration: hostRegistration{
				Platform: tc.platform, DeviceID: id, BoxID: "test-box",
				Agent: map[string]any{
					"controller_protocol": float64(2), "installed": tc.installed,
					"permissions": map[string]any{
						"windows_unified_access": true, "can_start": tc.canStart,
						"reason_code": tc.reason, "power_verifier": strings.Repeat("ab", 32),
						"lock_screen_update_available": tc.stale,
					},
				},
			}}
			registry := hostRegistry{consent: map[string]*consentBinding{}}
			if tc.paired {
				registry.consent[id] = &consentBinding{consentEnrollment: consentEnrollment{
					Owner: record.owner, Device: id, Box: record.registration.BoxID, EmbeddedVDD: tc.driverScope,
				}}
			}
			if action := registry.windowsAccessAction(id, record); action != tc.want {
				t.Fatalf("windowsAccessAction() = %q, want %q", action, tc.want)
			}
		})
	}
}
