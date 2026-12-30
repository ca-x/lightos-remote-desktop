package main

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"
)

type controlFailure struct {
	status int
	code   string
}

func (h *hostRegistry) control(w http.ResponseWriter, r *http.Request) {
	action := r.PathValue("action")
	switch action {
	case "wol-enable", "wol-disable", "power-read", "power-enable", "power-restore", "uninstall", "connect", "connect-ordinary", "connect-files", "start", "stop", "permissions", "permissions-check", "windows-refresh", "windows-driver", "install", "update", "update-confirmed":
	default:
		writeFailure(w, http.StatusMethodNotAllowed, "invalid_action")
		return
	}
	if r.Method != http.MethodPost {
		writeFailure(w, http.StatusMethodNotAllowed, "invalid_action")
		return
	}
	if r.Header.Get("Sec-Fetch-Site") == "cross-site" || !strings.HasPrefix(r.Header.Get("Content-Type"), "application/json") {
		writeFailure(w, http.StatusForbidden, "invalid_control_origin")
		return
	}
	if origin := r.Header.Get("Origin"); origin != "" && origin != "https://"+r.Host && origin != "http://"+r.Host {
		writeFailure(w, http.StatusForbidden, "invalid_control_origin")
		return
	}
	id := r.PathValue("id")
	h.mu.Lock()
	record, ok := h.hosts[id]
	if !ok || record.owner != owner(r) || record.registration.ControlService == "" || !record.until.After(time.Now()) {
		h.mu.Unlock()
		writeFailure(w, http.StatusConflict, "device_unavailable")
		return
	}
	binding := h.consent[id]
	if record.packageCommand || record.switchingRuntime() ||
		(action != "stop" && binding.matches(record) && binding.updatingUntil.After(time.Now())) {
		h.mu.Unlock()
		writeFailure(w, 409, "desktop_control_busy")
		return
	}
	if strings.HasPrefix(action, "wol-") {
		if action == "wol-enable" {
			if !record.accessEnabled() || !record.supportsWoL() {
				h.mu.Unlock()
				writeFailure(w, 409, "wol_unavailable")
				return
			}
			if len(record.wol) == 0 {
				h.cancelPowerRead(id)
				h.powerControl(w, r, id, record, "wol-probe")
				return
			}
		} else {
			if job := h.powerJobs[id]; job != nil && job.action == "wol-probe" {
				delete(h.powerJobs, id)
				job.cancel()
			}
			if err := h.saveWoL(id, record, nil); err != nil {
				h.mu.Unlock()
				writeFailure(w, 500, "desktop_preference_save_failed")
				return
			}
		}
		h.mu.Unlock()
		writeJSON(w, 200, map[string]bool{"wol_enabled": action == "wol-enable"})
		return
	}
	if strings.HasPrefix(action, "power-") {
		h.powerControl(w, r, id, record, strings.TrimPrefix(action, "power-"))
		return
	}
	kind := h.windowsAccessAction(id, record)
	maintenance := action == "windows-refresh" || action == "windows-driver"
	// A stale maintenance click must never start a new enrollment.
	if maintenance && action != "windows-"+kind {
		h.mu.Unlock()
		writeFailure(w, http.StatusConflict, "desktop_control_busy")
		return
	}
	if maintenance || (action == "permissions" && kind == "access") {
		h.cancelPowerRead(id)
		if job := h.windowsLockJobs[id].snapshot(record, time.Now()); job != nil && job.Phase != "done" {
			h.mu.Unlock()
			if job.Kind != kind {
				writeFailure(w, http.StatusConflict, "desktop_control_busy")
				return
			}
			writeJSON(w, http.StatusAccepted, map[string]bool{"accepted": true})
			return
		}
		if h.powerJobs[id] != nil || !h.startWindowsLockJob(id, record, kind, time.Now()) {
			h.mu.Unlock()
			writeFailure(w, http.StatusConflict, "desktop_control_busy")
			return
		}
		h.mu.Unlock()
		writeJSON(w, http.StatusAccepted, map[string]bool{"accepted": true})
		return
	}
	runtimeAction := action == "install" || action == "update" || action == "update-confirmed" || action == "uninstall"
	if job := h.powerJobs[id]; job != nil && (action == "permissions" || runtimeAction && job.action != "read") {
		h.mu.Unlock()
		writeFailure(w, 409, "power_busy")
		return
	}
	var promptUntil time.Time
	windowsPrompt := action == "permissions" && record.registration.Agent["target"] == "win32-x64"
	if action == "permissions" {
		if windowsPrompt && time.Now().Before(h.permissionPrompts[id]) {
			h.mu.Unlock()
			writeFailure(w, http.StatusConflict, "desktop_control_busy")
			return
		}
		h.allowPermissionPrompt(id)
		promptUntil = h.permissionPrompts[id]
	}
	if runtimeAction {
		h.changeRuntime(w, r, id, record, action)
		return
	}
	if action == "start" || action == "stop" {
		if !runtimeInstalled(record.registration.Agent, record.registration.Desktop.Ready) {
			h.mu.Unlock()
			writeFailure(w, http.StatusConflict, "desktop_unavailable")
			return
		}
		enable := action == "start"
		err := h.setDesktopAccess(id, record, enable)
		if !enable && err == nil {
			h.consent[id].closeStreams()
		}
		h.mu.Unlock()
		if err != nil {
			writeFailure(w, http.StatusInternalServerError, "desktop_preference_save_failed")
			return
		}
		writeJSON(w, http.StatusOK, map[string]bool{"accepted": true, "access_enabled": enable})
		return
	}
	// Keep connect-files for open viewers from the previous release.
	ordinary := action == "connect-ordinary" || action == "connect-files"
	var ordinaryLaunch *desktopSessions
	if action == "connect" || ordinary {
		// A paired service may predate audio or file transfer. Only an explicit
		// request may switch this session to the user's ordinary desktop.
		// Never trigger a permission prompt or change the pairing here.
		if ordinary {
			if !binding.allows(record) || !record.ordinaryWindowsDesktop() || h.windowsLockPending(id, record) {
				h.mu.Unlock()
				writeFailure(w, http.StatusConflict, "desktop_unavailable")
				return
			}
			// Wait for the requesting viewer to release its old socket.
			// Do not evict a controller that took over in the meantime.
			for stream := range binding.streams {
				if stream.viewer {
					h.mu.Unlock()
					writeFailure(w, http.StatusConflict, "desktop_control_busy")
					return
				}
			}
		} else if binding.ready(record) {
			h.mu.Unlock()
			if record.isCurrentDevice(currentDeviceID(r)) {
				writeFailure(w, http.StatusConflict, "consent_unavailable")
				return
			}
			writeJSON(w, http.StatusAccepted, map[string]bool{"accepted": true})
			return
		}
		if record.isCurrentDevice(currentDeviceID(r)) || !record.canLaunch() {
			h.mu.Unlock()
			writeFailure(w, http.StatusConflict, "desktop_unavailable")
			return
		}
		start, err := h.prepareDesktopLaunch(id, record)
		if err != nil {
			h.mu.Unlock()
			writeFailure(w, 500, "desktop_preference_save_failed")
			return
		}
		if ordinary {
			// The regular desktop registration retires the relay. Keep its
			// idle streams intact until the PC has accepted the start.
			ordinaryLaunch = h.hosts[id].sessions
		}
		// A successful permissions probe can clear the crash code while
		// the same previously ready desktop is still on its restart timer.
		restarting := record.registration.Desktop.Enabled && !record.desktopReady() &&
			(record.readyEpoch != "" || record.registration.Agent["error"] == "desktop_process_stopped")
		if !start || restarting {
			h.mu.Unlock()
			if start {
				defer h.finishDesktopStart(id, record)
			}
			if restarting && !h.waitForRestart(r.Context(), id, record) {
				writeFailure(w, http.StatusConflict, "desktop_restarting")
				return
			}
			writeJSON(w, http.StatusAccepted, map[string]bool{"accepted": true})
			return
		}
		if permissions, _ := record.registration.Agent["permissions"].(map[string]any); permissions["can_start"] != true {
			h.allowPermissionPrompt(id)
		}
		defer h.finishDesktopStart(id, record)
		action = "start"
	}
	h.mu.Unlock()
	ctx, cancel := context.WithTimeout(r.Context(), 12*time.Second)
	defer cancel()
	reply, failure := forwardHostControl(ctx, record, action)
	if failure != nil {
		if ordinaryLaunch != nil {
			// A rejected launch must not hide a working service for the
			// full unused-launch timeout. A late start is stopped by register.
			h.mu.Lock()
			current := h.hosts[id]
			if current.sessions == ordinaryLaunch && !current.registration.Desktop.Enabled && len(ordinaryLaunch.connections) == 0 {
				current.sessions = nil
				if h.saveDesktopState(id, current) == nil && ordinaryLaunch.timer != nil {
					ordinaryLaunch.timer.Stop()
				}
			}
			h.mu.Unlock()
		}
		if windowsPrompt {
			h.mu.Lock()
			if h.permissionPrompts[id] == promptUntil {
				delete(h.permissionPrompts, id)
			}
			h.mu.Unlock()
		}
		writeFailure(w, failure.status, failure.code)
		return
	}
	state, _ := reply["state"].(map[string]any)
	if action == "permissions" && needsWindowsCaptureAuthorization(state) {
		h.deliverWindowsCaptureRequest(ctx, id, record, promptUntil, reply)
		state, _ = reply["state"].(map[string]any)
	}
	if state != nil {
		h.mu.Lock()
		if current, exists := h.hosts[id]; exists && current.owner == record.owner && current.registration.ControlService == record.registration.ControlService {
			// A Windows wake can acknowledge "requesting" before the worker
			// claims the prompt. A heartbeat during that wait may already
			// contain the final result. Keep it in both the registry and reply.
			if windowsPrompt && !current.until.Equal(record.until) {
				if !current.sameWindowsRuntime(record) || !current.until.After(time.Now()) {
					h.mu.Unlock()
					writeFailure(w, http.StatusConflict, "device_unavailable")
					return
				}
				reply["state"] = current.registration.Agent
			} else {
				current.registration.Agent = state
				h.hosts[id] = current
			}
		}
		h.mu.Unlock()
	}
	writeJSON(w, http.StatusAccepted, reply)
}

func needsWindowsCaptureAuthorization(state map[string]any) bool {
	permissions, _ := state["permissions"].(map[string]any)
	return state["target"] == "win32-x64" && permissions["request_mode"] == "system" &&
		permissions["screen"] != "granted"
}

// Only the authenticated power worker consumes a live one-use prompt.
// A different deadline means cancellation or a newer request, not delivery.
func (h *hostRegistry) windowsPromptPending(id string, record hostRecord, until time.Time, reply map[string]any, cancel bool) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	deadline, pending := h.permissionPrompts[id]
	current := h.hosts[id]
	if !pending && current.until.After(time.Now()) && current.sameWindowsRuntime(record) {
		if powerVerifier(record) != "" {
			reply["permission_request_delivered"] = true
		}
		return false
	}
	if deadline == until {
		if !cancel && time.Now().Before(deadline) && current.until.After(time.Now()) {
			return true
		}
		delete(h.permissionPrompts, id)
	}
	reply["permission_request_deferred"] = true
	return false
}

// A controller acknowledges the wake even when a read-only probe occupies
// its worker. With the managed runtime, the claim confirms actual delivery.
func (h *hostRegistry) deliverWindowsCaptureRequest(parent context.Context, id string, record hostRecord, until time.Time, reply map[string]any) {
	ctx, cancel := context.WithTimeout(parent, 8*time.Second)
	defer cancel()
	ticker := time.NewTicker(250 * time.Millisecond)
	defer ticker.Stop()
	nextWake := time.Now().Add(time.Second)
	for h.windowsPromptPending(id, record, until, reply, ctx.Err() != nil) {
		state, _ := reply["state"].(map[string]any)
		p, _ := state["permissions"].(map[string]any)
		if !needsWindowsCaptureAuthorization(state) ||
			(powerVerifier(record) == "" && p["requesting"] == true) {
			return
		}
		// Check the one-use prompt after each tick, immediately before
		// retrying a dropped wake. A consumed prompt must never be rearmed.
		if p["requesting"] != true && !time.Now().Before(nextWake) && ctx.Err() == nil {
			authorization, failure := forwardHostControl(ctx, record, "permissions")
			if failure != nil {
				h.windowsPromptPending(id, record, until, reply, true)
				return
			}
			reply["state"] = authorization["state"]
			nextWake = time.Now().Add(time.Second)
			continue
		}
		select {
		case <-ctx.Done():
		case <-ticker.C:
		}
	}
}

func forwardHostControl(parent context.Context, record hostRecord, action string) (map[string]any, *controlFailure) {
	ctx, cancel := context.WithTimeout(parent, 12*time.Second)
	defer cancel()
	api, device, err := ownedDevice(ctx, record.owner, record.registration.DeviceID)
	if err != nil {
		return nil, &controlFailure{503, "device_unavailable"}
	}
	defer api.Close()
	proxy, err := api.NewDeviceProxy(device.GetDeviceApiUrl())
	if err != nil {
		return nil, &controlFailure{503, "device_unavailable"}
	}
	token, err := proxy.GetAuthToken(ctx)
	proxy.Close()
	if err != nil {
		return nil, &controlFailure{503, "device_authorization_failed"}
	}
	target, err := url.Parse(device.GetDeviceApiUrl())
	if err != nil || target.Scheme != "https" || target.Host == "" || target.User != nil || target.RawQuery != "" || target.Fragment != "" {
		return nil, &controlFailure{503, "device_unavailable"}
	}
	target.Path = strings.TrimRight(target.Path, "/") + "/s/" + record.registration.ControlService + "/" + action
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, target.String(), strings.NewReader("{}"))
	if err != nil {
		return nil, &controlFailure{503, "device_unavailable"}
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("lzc_dapi_auth_token", token.Token)
	req.Header.Set("X-Lazycat-Remote-Agent", record.registration.ControlPassword)
	client := &http.Client{Timeout: 12 * time.Second, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
	response, err := client.Do(req)
	if err != nil {
		return nil, &controlFailure{502, "control_unavailable"}
	}
	defer response.Body.Close()
	if response.StatusCode == http.StatusConflict {
		var failure struct {
			Error string `json:"error"`
		}
		if json.NewDecoder(io.LimitReader(response.Body, 8192)).Decode(&failure) == nil && failure.Error == "update_confirmation_required" {
			return nil, &controlFailure{409, failure.Error}
		}
	}
	if response.StatusCode != http.StatusAccepted && response.StatusCode != http.StatusOK {
		return nil, &controlFailure{502, "control_rejected"}
	}
	var reply map[string]any
	if json.NewDecoder(io.LimitReader(response.Body, 8192)).Decode(&reply) != nil {
		return nil, &controlFailure{502, "invalid_control_response"}
	}
	return reply, nil
}
