package main

import (
	"context"
	"time"
)

// An idle Mac may not have checked its existing OS grants yet. A physical
// device list can request the same read-only check as the manager page without
// delaying the list or prompting for permission. Only the agent's subsequent
// registration changes connection eligibility.
func (h *hostRegistry) refreshMacCatalogPermissions(owner, viewingDevice string) {
	if owner == "" {
		return
	}
	now := time.Now()
	h.mu.Lock()
	defer h.mu.Unlock()
	for id, record := range h.hosts {
		if h.catalogPermissionChecks >= 4 {
			return
		}
		if record.source != nil || record.owner != owner || !record.until.After(now) ||
			record.isCurrentDevice(viewingDevice) || record.registration.Platform != "darwin" ||
			now.Before(record.catalogPermissionCheck) || !record.accessEnabled() ||
			record.removal || record.packageCommand || record.switchingRuntime() ||
			(record.stop != nil && record.stopStatus() != "disabled") {
			continue
		}
		agent := record.registration.Agent
		permissions, _ := agent["permissions"].(map[string]any)
		if agent["permission_check"] != true || permissions["requesting"] == true ||
			(permissions["screen"] != "unknown" && permissions["input"] != "unknown") {
			continue
		}
		record.catalogPermissionCheck = now.Add(15 * time.Second)
		h.hosts[id] = record
		h.catalogPermissionChecks++
		go h.checkMacCatalogPermissions(record)
	}
}

func (h *hostRegistry) checkMacCatalogPermissions(record hostRecord) {
	defer func() {
		h.mu.Lock()
		h.catalogPermissionChecks--
		h.mu.Unlock()
	}()
	ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
	defer cancel()
	_, _ = forwardHostControl(ctx, record, "permissions-check")
}
