package main

import (
	"bytes"
	"encoding/json"
	"image/png"
	"net/http"
	"strconv"
	"sync"
	"time"
	"unicode/utf8"

	"github.com/gorilla/websocket"
)

// A clipboard is scoped to the authenticated account. Only the switch is
// persisted. The last value is discarded when sharing stops or everyone leaves.
type clipboardRelay struct {
	mu    sync.Mutex
	rooms map[string]*clipboardRoom
}

type clipboardRoom struct {
	enabled  bool
	peers    map[chan struct{}]struct{}
	sender   chan struct{}
	data     []byte
	revision uint64
}

func (room *clipboardRoom) notify() {
	for peer := range room.peers {
		select {
		case peer <- struct{}{}:
		default: // The writer will pick up the most recent revision.
		}
	}
}

// Byte 1 is UTF-8 plain text, byte 2 is a PNG. Never accept executable
// clipboard formats, files, remote commands, or a client-supplied account ID.
func validClipboard(data []byte) bool {
	if len(data) < 2 {
		return false
	}
	switch data[0] {
	case 1:
		return len(data)-1 <= 64<<10 && utf8.Valid(data[1:]) && bytes.IndexByte(data[1:], 0) < 0
	case 2:
		size, err := png.DecodeConfig(bytes.NewReader(data[1:]))
		return err == nil && size.Width <= 8192 && size.Height <= 8192 && size.Width*size.Height <= 33554432
	}
	return false
}

func (relay *clipboardRelay) serve(w http.ResponseWriter, r *http.Request) {
	user := owner(r)
	origin, site := r.Header.Get("Origin"), r.Header.Get("Sec-Fetch-Site")
	if user == "" || (site != "" && site != "same-origin") ||
		(origin != "https://"+r.Host && origin != "http://"+r.Host) {
		writeFailure(w, http.StatusForbidden, "invalid_clipboard_origin")
		return
	}
	up := websocket.Upgrader{HandshakeTimeout: 5 * time.Second}
	ws, err := up.Upgrade(w, r, nil)
	if err != nil {
		return
	}
	defer ws.Close()
	ws.SetReadLimit((8 << 20) + 1)
	ws.SetReadDeadline(time.Now().Add(60 * time.Second))
	ws.SetPongHandler(func(string) error { return ws.SetReadDeadline(time.Now().Add(60 * time.Second)) })

	peer := make(chan struct{}, 1)
	relay.mu.Lock()
	if relay.rooms == nil {
		relay.rooms = make(map[string]*clipboardRoom)
	}
	room := relay.rooms[user]
	if room == nil {
		prefs, err := readPreferences(user)
		if err != nil {
			relay.mu.Unlock()
			return
		}
		choice, saved := prefs["clipboard-sync"]
		room = &clipboardRoom{enabled: !saved || string(choice) == `"on"`, peers: make(map[chan struct{}]struct{})}
		relay.rooms[user] = room
	}
	if len(room.peers) >= 32 {
		relay.mu.Unlock()
		return
	}
	room.peers[peer] = struct{}{}
	peer <- struct{}{}
	relay.mu.Unlock()
	defer func() {
		relay.mu.Lock()
		delete(room.peers, peer)
		if len(room.peers) == 0 {
			delete(relay.rooms, user)
		}
		relay.mu.Unlock()
		close(peer)
	}()
	go func() {
		defer ws.Close()
		ping := time.NewTicker(20 * time.Second)
		defer ping.Stop()
		var last string
		var seen uint64
		for {
			select {
			case _, ok := <-peer:
				if !ok {
					return
				}
				relay.mu.Lock()
				state := "off"
				if room.enabled {
					state = "on"
				}
				data, revision, sender := room.data, room.revision, room.sender
				relay.mu.Unlock()
				ws.SetWriteDeadline(time.Now().Add(12 * time.Second))
				if state != last {
					if ws.WriteMessage(websocket.TextMessage, []byte(state)) != nil {
						return
					}
					last = state
				}
				if revision != seen && sender != peer && data != nil {
					if ws.WriteMessage(websocket.BinaryMessage, data) != nil {
						return
					}
				}
				seen = revision
			case now := <-ping.C:
				if ws.WriteControl(websocket.PingMessage, nil, now.Add(3*time.Second)) != nil {
					return
				}
			}
		}
	}()
	for {
		kind, data, err := ws.ReadMessage()
		if err != nil {
			return
		}
		switch kind {
		case websocket.TextMessage:
			if !bytes.Equal(data, []byte("on")) && !bytes.Equal(data, []byte("off")) {
				return
			}
			relay.mu.Lock()
			choice := string(data)
			_, err := savePreferences(user, controlPreferences{"clipboard-sync": json.RawMessage(strconv.Quote(choice))})
			if err == nil {
				room.enabled = choice == "on"
				if !room.enabled {
					room.data = nil
					room.sender = nil
					room.revision++
				}
				room.notify()
			}
			relay.mu.Unlock()
			if err != nil {
				return
			}
		case websocket.BinaryMessage:
			if !validClipboard(data) {
				return
			}
			relay.mu.Lock()
			if room.enabled && !bytes.Equal(room.data, data) {
				room.data, room.sender = data, peer
				room.revision++
				room.notify()
			}
			relay.mu.Unlock()
		}
	}
}
