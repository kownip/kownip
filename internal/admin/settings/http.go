package settings

import (
	"encoding/json"
	"log/slog"
	"net"
	"net/http"

	"github.com/kownip/moss/internal/platform/api"
	"github.com/kownip/moss/internal/platform/config"
)

// Handler serves GET and PATCH /api/v1/admin/config.
type Handler struct {
	svc *Service
	log *slog.Logger
}

// New builds the handler over svc. log may be nil.
func New(svc *Service, log *slog.Logger) *Handler {
	return &Handler{svc: svc, log: log}
}

// Routes registers the endpoints on r.
func (h *Handler) Routes(r api.Router) {
	r.Handle("GET /api/v1/admin/config", api.Handle(h.get, h.log))
	r.Handle("PATCH /api/v1/admin/config", api.Handle(h.patch, h.log))
}

// settingJSON is the wire shape of one ConfigSetting.
type settingJSON struct {
	Key             string             `json:"key"`
	Name            string             `json:"name"`
	Label           string             `json:"label"`
	Page            string             `json:"page"`
	Type            config.SettingType `json:"type"`
	Value           *any               `json:"value,omitempty"`
	Set             *bool              `json:"set,omitempty"`
	Source          config.Source      `json:"source"`
	Default         *any               `json:"default,omitempty"`
	Writable        bool               `json:"writable"`
	Advanced        bool               `json:"advanced"`
	RestartRequired bool               `json:"restart_required"`
	Minimum         *int               `json:"minimum,omitempty"`
	Maximum         *int               `json:"maximum,omitempty"`
	Options         []string           `json:"options,omitempty"`
	Description     string             `json:"description"`
}

type configJSON struct {
	Items []settingJSON `json:"items"`
}

func (h *Handler) get(w http.ResponseWriter, r *http.Request) error {
	resolved, err := h.svc.Get(r.Context())
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, toJSON(resolved))
	return nil
}

func (h *Handler) patch(w http.ResponseWriter, r *http.Request) error {
	// Until accounts exist a settings write is accepted only from the machine
	// running moss. GET is open, like the rest of the read API.
	if !peerLoopback(r.RemoteAddr) {
		return api.Errorf(http.StatusForbidden, "loopback_only",
			"settings can be changed only from a loopback address until accounts exist")
	}
	var patch map[string]json.RawMessage
	if err := api.DecodeJSON(w, r, &patch); err != nil {
		return err
	}
	resolved, err := h.svc.Patch(r.Context(), patch)
	if err != nil {
		return err
	}
	api.WriteJSON(w, http.StatusOK, toJSON(resolved))
	return nil
}

func toJSON(resolved []config.Resolved) configJSON {
	items := make([]settingJSON, 0, len(resolved))
	for _, r := range resolved {
		item := settingJSON{
			Key:             r.Key,
			Name:            r.Name,
			Label:           r.Label,
			Page:            r.Page,
			Type:            r.Type,
			Source:          r.Source,
			Writable:        r.Writable,
			Advanced:        r.Advanced,
			RestartRequired: r.RestartRequired,
			Description:     r.Description,
		}
		if r.Type == config.TypeSecret {
			set := r.Set
			item.Set = &set
			items = append(items, item)
			continue
		}
		value := any(r.Value.String)
		if r.Type == config.TypeInteger {
			value = r.Value.Integer
		}
		item.Value = &value

		if r.HasDefault {
			def := any(r.Default)
			if r.Type == config.TypeInteger {
				// The registry stores defaults as text; the wire type is an
				// integer, matching value.
				n := 0
				if v, err := r.Setting.Parse(r.Default); err == nil {
					n = v.Integer
				}
				def = n
			}
			item.Default = &def
		}
		if r.Type == config.TypeInteger {
			minimum := r.Min
			item.Minimum = &minimum
			if r.Max > 0 {
				maximum := r.Max
				item.Maximum = &maximum
			}
		}
		if r.Type == config.TypeEnum {
			item.Options = append([]string(nil), r.Options...)
		}
		items = append(items, item)
	}
	return configJSON{Items: items}
}

// peerLoopback reports whether addr (an http.Request RemoteAddr) is a loopback
// peer.
func peerLoopback(addr string) bool {
	host, _, err := net.SplitHostPort(addr)
	if err != nil {
		host = addr
	}
	if host == "localhost" {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && ip.IsLoopback()
}
