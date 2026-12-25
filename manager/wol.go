package main

import (
	"context"
	"net"
	"net/http"
	"net/netip"
	"strings"
	"time"

	sdk "gitee.com/linakesi/lzc-sdk/lang/go"
	"gitee.com/linakesi/lzc-sdk/lang/go/common"
	"google.golang.org/grpc/metadata"
)

const wolCooldown = time.Minute

type wolAdapter struct {
	MAC string       `json:"mac"`
	LAN netip.Prefix `json:"lan"` // Host address and prefix length, not an arbitrary destination.
}

func (a wolAdapter) mac() net.HardwareAddr {
	mac, err := net.ParseMAC(a.MAC)
	if err != nil || len(mac) != 6 || mac[0]&1 != 0 || mac.String() == "00:00:00:00:00:00" {
		return nil
	}
	return mac
}

func (a wolAdapter) valid() bool {
	ip := a.LAN.Addr()
	return a.mac() != nil && a.LAN.IsValid() && a.LAN.Bits() >= 8 && a.LAN.Bits() <= 30 &&
		ip.Is4() && ip.IsGlobalUnicast() && a.LAN.Masked().Addr() != ip && wolBroadcast(a.LAN) != ip
}

func wolBroadcast(lan netip.Prefix) netip.Addr {
	b := lan.Masked().Addr().As4()
	for bit := lan.Bits(); bit < 32; bit++ {
		b[bit/8] |= 0x80 >> (bit % 8)
	}
	return netip.AddrFrom4(b)
}

func (r hostRecord) supportsWoL() bool {
	permissions, _ := r.registration.Agent["permissions"].(map[string]any)
	return powerVerifier(r) != "" && permissions["wol_probe_supported"] == true
}

func (h *hostRegistry) saveWoL(id string, record hostRecord, adapters []wolAdapter) error {
	updated := record
	updated.wol = adapters
	h.hosts[id] = updated
	if err := h.persist(); err != nil {
		h.hosts[id] = record
		return err
	}
	return nil
}

func (h *hostRegistry) finishWoLProbe(w http.ResponseWriter, ctx context.Context, id string, job *powerJob) {
	if len(job.wol) == 0 {
		writeFailure(w, 409, "wol_adapter_unavailable")
		return
	}
	if err := requestWoLSender(ctx, "probe", job.wol); err != nil {
		if err == errWoLLAN {
			writeFailure(w, 409, "wol_lan_unavailable")
		} else {
			writeFailure(w, 503, "wol_unavailable")
		}
		return
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	record := h.hosts[id]
	if ctx.Err() != nil || h.powerJobs[id] != job || record.registration.ControlService != job.controlService ||
		powerVerifier(record) != job.verifier || !record.until.After(time.Now()) || !record.accessEnabled() || record.removal {
		writeFailure(w, 409, "device_unavailable")
		return
	}
	if err := h.saveWoL(id, record, job.wol); err != nil {
		writeFailure(w, 500, "desktop_preference_save_failed")
		return
	}
	writeJSON(w, 200, map[string]bool{"wol_enabled": true})
}

func (r hostRecord) shouldWake(now time.Time) bool {
	return len(r.wol) > 0 && r.registration.DeviceID != "" && r.source == nil && r.accessEnabled() &&
		!r.removal && !r.packageCommand && !r.switchingRuntime() && !r.until.After(now) && !r.wolAttempt.After(now)
}

// Only a visible page entry calls this endpoint. A regular list read is side-effect free.
func (h *hostRegistry) wakeOnEntry(w http.ResponseWriter, r *http.Request) {
	if r.Header.Get("Sec-Fetch-Site") == "cross-site" || !strings.HasPrefix(r.Header.Get("Content-Type"), "application/json") {
		writeFailure(w, 403, "invalid_control_origin")
		return
	}
	if origin := r.Header.Get("Origin"); origin != "" && origin != "https://"+r.Host && origin != "http://"+r.Host {
		writeFailure(w, 403, "invalid_control_origin")
		return
	}
	uid, viewing := owner(r), currentDeviceID(r)
	h.mu.Lock()
	var ids []string
	now := time.Now()
	if h.wolOpening == nil {
		h.wolOpening = make(map[string]bool)
	}
	if !h.wolOpening[uid] {
		for id, record := range h.hosts {
			if record.owner == uid && !record.isCurrentDevice(viewing) && record.shouldWake(now) {
				ids = append(ids, id)
			}
		}
		if len(ids) > 0 {
			h.wolOpening[uid] = true
		}
	}
	h.mu.Unlock()
	if len(ids) > 0 {
		go h.wakeDevices(uid, viewing, ids)
	}
	w.WriteHeader(http.StatusNoContent)
}

func (h *hostRegistry) wakeDevices(uid, viewing string, ids []string) {
	defer func() {
		h.mu.Lock()
		delete(h.wolOpening, uid)
		h.mu.Unlock()
	}()
	ctx, cancel := context.WithTimeout(context.Background(), 8*time.Second)
	defer cancel()
	api, err := sdk.NewAPIGateway(ctx)
	if err != nil {
		return
	}
	defer api.Close()
	ctx = metadata.NewOutgoingContext(ctx, metadata.Pairs("X-Hc-User-Id", uid, "X_LZCAPI_UID", uid))
	// Recheck the box's current ownership, including offline devices. A stale
	// registration must not wake a device that the owner has unbound.
	devices, err := api.Devices.ListEndDevices(ctx, &common.ListEndDeviceRequest{Uid: uid})
	if err != nil {
		return
	}
	offline := make(map[string]bool)
	for _, device := range devices.GetDevices() {
		if !device.GetIsOnline() {
			offline[device.GetUniqueDeivceId()] = true
		}
	}
	for _, id := range ids {
		if ctx.Err() != nil {
			return
		}
		h.mu.Lock()
		record := h.hosts[id]
		now := time.Now()
		if record.owner == uid && offline[record.registration.DeviceID] && !record.isCurrentDevice(viewing) && record.shouldWake(now) {
			// Deduplicate by verified device identity, even if a new runtime
			// registered under a different host ID.
			for otherID, other := range h.hosts {
				if other.sameDevice(record) {
					other.wolAttempt = now.Add(wolCooldown)
					h.hosts[otherID] = other
				}
			}
			// The helper does only bounded local I/O. Keep the final eligibility
			// check and send ordered against disabling, re-registration and removal.
			send, stop := context.WithTimeout(ctx, 350*time.Millisecond)
			_ = requestWoLSender(send, "wake", record.wol)
			stop()
		}
		h.mu.Unlock()
	}
}
