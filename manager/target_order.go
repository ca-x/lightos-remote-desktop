package main

import (
	"encoding/json"
	"errors"
	"io"
	"log"
	"mime"
	"net/http"
	"os"
	"path/filepath"
	"sort"
	"sync"
)

var targetOrderLock sync.Mutex

func targetOrderFile(user string) string {
	return filepath.Join(storageDirectory(), "target-order", hostID(user, "target-order")+".json")
}

func readTargetOrder(user string) ([]string, error) {
	data, err := os.ReadFile(targetOrderFile(user))
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var ids []string
	err = json.Unmarshal(data, &ids)
	return ids, err
}

func sortTargets(user string, targets []desktopTarget) {
	ids, err := readTargetOrder(user)
	if err != nil {
		log.Printf("Could not read desktop order: %v", err)
		ids = nil
	}
	rank := make(map[string]int, len(ids))
	for i, id := range ids {
		rank[id] = i
	}
	sort.Slice(targets, func(i, j int) bool {
		a, b := targets[i], targets[j]
		ri, iKnown := rank[a.ID]
		rj, jKnown := rank[b.ID]
		if iKnown != jKnown {
			return iKnown
		}
		if ri != rj {
			return ri < rj
		}
		if a.Name != b.Name {
			return a.Name < b.Name
		}
		return a.ID < b.ID
	})
}

func saveTargetOrder(user string, ids []string, selected map[string]bool) error {
	targetOrderLock.Lock()
	defer targetOrderLock.Unlock()
	previous, err := readTargetOrder(user)
	if err != nil {
		return err
	}
	// A filtered list or temporarily unavailable source may omit cards.
	// Keep their slots intact and reorder only the submitted cards.
	order := previous[:0]
	seen := make(map[string]bool, len(previous))
	for _, id := range previous {
		if !validHostID(id) || seen[id] {
			continue
		}
		seen[id] = true
		if selected[id] {
			id, ids = ids[0], ids[1:]
		}
		order = append(order, id)
	}
	order = append(order, ids...)
	path := targetOrderFile(user)
	if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		return err
	}
	tmp, err := os.CreateTemp(filepath.Dir(path), ".order-*")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	writeErr := json.NewEncoder(tmp).Encode(order)
	closeErr := tmp.Close()
	if writeErr != nil {
		return writeErr
	}
	if closeErr != nil {
		return closeErr
	}
	return os.Rename(tmp.Name(), path)
}

func (h *hostRegistry) targetOrder(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPut {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	user := owner(r)
	if user == "" {
		writeFailure(w, 401, "login_required")
		return
	}
	site, origin := r.Header.Get("Sec-Fetch-Site"), r.Header.Get("Origin")
	if (site != "" && site != "same-origin") || (origin != "" && origin != "https://"+r.Host && origin != "http://"+r.Host) {
		writeFailure(w, 403, "invalid_origin")
		return
	}
	if t, _, _ := mime.ParseMediaType(r.Header.Get("Content-Type")); t != "application/json" {
		writeFailure(w, 415, "json_required")
		return
	}
	var request struct {
		IDs []string `json:"ids"`
	}
	dec := json.NewDecoder(http.MaxBytesReader(w, r.Body, 160<<10))
	dec.DisallowUnknownFields()
	if dec.Decode(&request) != nil || dec.Decode(new(any)) != io.EOF || len(request.IDs) == 0 || len(request.IDs) > 4096 {
		writeFailure(w, 400, "invalid_target_order")
		return
	}
	selected := make(map[string]bool, len(request.IDs))
	h.mu.Lock()
	for _, id := range request.IDs {
		if !validHostID(id) || selected[id] || h.hosts[id].owner != user {
			h.mu.Unlock()
			writeFailure(w, 400, "invalid_target_order")
			return
		}
		selected[id] = true
	}
	h.mu.Unlock()
	if err := saveTargetOrder(user, request.IDs, selected); err != nil {
		log.Printf("Could not save desktop order: %v", err)
		writeFailure(w, 500, "target_order_unavailable")
		return
	}
	writeJSON(w, 200, request)
}
