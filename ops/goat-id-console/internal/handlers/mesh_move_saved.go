package handlers

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"log/slog"
	"net/http"
	"slices"
	"strings"
	"time"

	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/audit"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/kratos"
	"github.com/usareur-af/goatcore/ops/goat-id-console/internal/onboardstore"
)

const meshMoveReviewRetention = 7 * 24 * time.Hour
const meshMoveReviewAuditAction = "mesh_move_declaration_review"
const meshMoveReceiptNotice = "Preview and confirm a fresh move to prepare YAML."

type meshMoveSavedResult struct {
	From        string               `json:"from_group"`
	To          string               `json:"to_group"`
	Declaration *meshMoveDeclaration `json:"declaration,omitempty"`
	Error       string               `json:"error,omitempty"`
}

func (r meshMoveSavedResult) hasReviewedDeclaration(peerID string) bool {
	if !r.Declaration.bindsPeer(peerID) || r.Declaration.Effective == nil {
		return false
	}
	return meshMoveGroupRefusal(r.From, r.To) == "" &&
		meshMoveGroupRefusal(r.Declaration.Effective.Add...) == "" &&
		meshMoveGroupRefusal(r.Declaration.Effective.Remove...) == ""
}

type meshMoveReviewView struct {
	ID        string
	PeerID    string
	From      string
	To        string
	Error     string
	ExpiresAt string
	JSON      string
}

func meshMoveOperationID(proof meshMoveConfirmation) string {
	digest := sha256.Sum256([]byte(proof.Nonce))
	return "move-" + hex.EncodeToString(digest[:16])
}

func writeSavedMeshMoveReview(w http.ResponseWriter, row onboardstore.MeshMoveReview, withholdReason string) {
	w.Header().Set("X-Move-Operation-ID", row.ID)
	w.Header().Set("X-Move-Expires-At", row.ExpiresAt.UTC().Format(time.RFC3339))
	var result meshMoveSavedResult
	if err := json.Unmarshal([]byte(row.Result), &result); err != nil {
		http.Error(w, "The saved move result could not be read.", http.StatusServiceUnavailable)
		return
	}
	if row.Status != http.StatusOK {
		http.Error(w, result.Error, row.Status)
		return
	}
	if !result.hasReviewedDeclaration(row.PeerID) {
		http.Error(w, "The saved declaration lacks a current warrant review. Preview the move again.", http.StatusConflict)
		return
	}
	state := "declaration_ready"
	if withholdReason != "" {
		state = "saved_review"
		result.Declaration = nil
	}
	w.Header().Set("Content-Type", "application/json")
	if err := json.NewEncoder(w).Encode(struct {
		meshMoveSavedResult
		ConfirmationState string `json:"confirmation_state"`
		OperationID       string `json:"operation_id"`
		ExpiresAt         string `json:"expires_at"`
		Notice            string `json:"notice,omitempty"`
	}{result, state, row.ID, row.ExpiresAt.UTC().Format(time.RFC3339), withholdReason}); err != nil {
		slog.Warn("could not write saved mesh move response", "operation_id", row.ID, "error", err)
	}
}

func (s *Server) getSavedMeshMoveReview(ctx context.Context, id string) (onboardstore.MeshMoveReview, error) {
	if s.Onboard == nil {
		return onboardstore.MeshMoveReview{}, errors.New("move review store unavailable")
	}
	return s.Onboard.GetMeshMoveReview(ctx, id, time.Now())
}

func (s *Server) saveMeshMoveReview(w http.ResponseWriter, r *http.Request, binding meshMoveBinding, id string, status int, result meshMoveSavedResult) {
	payload, err := json.Marshal(result)
	if err != nil {
		http.Error(w, "The console could not encode the move result. Preview the move again before confirming.", http.StatusServiceUnavailable)
		return
	}
	now := time.Now().UTC()
	identity, _ := r.Context().Value(browserTargetKey{}).(*kratos.Identity)
	details := map[string]interface{}{
		"operation_id": id, "site": binding.Site, "peer_id": binding.Peer,
		"from_group": binding.From, "to_group": binding.To,
	}
	outcome, message := "ok", ""
	if status == http.StatusOK {
		details["state"] = "declaration_ready"
	} else {
		outcome, message = "refused", "Declaration preparation failed."
		if status >= http.StatusInternalServerError {
			outcome = "error"
		}
		details["state"] = "preparation_failed"
		details["http_status"] = status
	}
	event := newAuditEvent(r, actorFromCtx(r.Context()), meshMoveReviewAuditAction, identity, binding.Realm, nil, details, false, outcome, message)
	event.TS = now
	row, created, err := s.Onboard.SaveMeshMoveReview(r.Context(), onboardstore.MeshMoveReview{
		ID: id, ActorID: binding.ActorID, Realm: binding.Realm, Identity: binding.Identity,
		Site: binding.Site, PeerID: binding.Peer, Status: status, Result: string(payload),
		SavedAt: now, ExpiresAt: now.Add(meshMoveReviewRetention),
	}, event)
	if err != nil {
		slog.WarnContext(r.Context(), "could not save mesh move review and audit event", "operation_id", id, "error", err)
		http.Error(w, "The console could not save the move result. Preview the move again before confirming.", http.StatusServiceUnavailable)
		return
	}
	if created {
		// Mirror the committed record to existing console audit sinks.
		s.Audit.Emit(r.Context(), event)
	} else if row.Status == http.StatusOK {
		writeSavedMeshMoveReview(w, row, meshMoveReceiptNotice)
		return
	}
	writeSavedMeshMoveReview(w, row, result.Error)
}

func (s *Server) recentAuditEvents(ctx context.Context, limit int, target string) ([]audit.Event, bool) {
	ringLimit := limit
	if target != "" {
		ringLimit = 0 // Filter all retained ring entries before limiting the view.
	}
	events := s.Audit.Recent(ringLimit)
	if target != "" {
		events = slices.DeleteFunc(events, func(event audit.Event) bool {
			return event.Target.Email != target && !strings.HasPrefix(event.Target.InviteTokenPrefix, target)
		})
	}
	if s.Onboard == nil {
		return events[:min(len(events), limit)], false
	}
	moveEvents, err := s.Onboard.RecentMeshMoveAudit(ctx, limit, target)
	if err != nil {
		slog.WarnContext(ctx, "could not load durable mesh move audit records", "error", err)
		return events[:min(len(events), limit)], true
	}
	operations := make(map[string]bool, len(moveEvents))
	for _, event := range moveEvents {
		if id, ok := event.After["operation_id"].(string); ok {
			operations[id] = true
		}
	}
	for _, event := range events {
		id, _ := event.After["operation_id"].(string)
		if event.Action != meshMoveReviewAuditAction || !operations[id] {
			moveEvents = append(moveEvents, event)
		}
	}
	slices.SortStableFunc(moveEvents, func(a, b audit.Event) int { return b.TS.Compare(a.TS) })
	return moveEvents[:min(len(moveEvents), limit)], false
}

func (s *Server) loadMeshMoveReviews(r *http.Request, user *userDetail) {
	actor := actorFromCtx(r.Context())
	if !user.CanMovePeer || actor.IdentityID == "" || s.Onboard == nil {
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), meshMovePageReadBudget)
	defer cancel()
	rows, err := s.Onboard.ListMeshMoveReviews(ctx, actor.IdentityID, idpFromCtx(r.Context()).Key,
		r.PathValue("id"), strings.TrimSpace(s.Cfg.NotifyGoatnet), time.Now())
	if err != nil {
		slog.WarnContext(r.Context(), "could not load mesh move reviews", "error", err)
		user.MoveReviewsUnavailable = true
		return
	}
	user.MoveReviews = make(map[string]meshMoveReviewView)
	for _, row := range rows {
		var result meshMoveSavedResult
		if err := json.Unmarshal([]byte(row.Result), &result); err != nil {
			user.MoveReviewsUnavailable = true
			continue
		}
		success := row.Status == http.StatusOK
		if success && !result.hasReviewedDeclaration(row.PeerID) {
			continue
		}
		view := meshMoveReviewView{
			ID: row.ID, PeerID: row.PeerID, From: result.From, To: result.To,
			Error: result.Error, ExpiresAt: row.ExpiresAt.UTC().Format(time.RFC3339),
		}
		user.SavedMoveReviews = append(user.SavedMoveReviews, view)
		if _, exists := user.MoveReviews[row.PeerID]; exists {
			continue
		}
		// Pre-fill the dialog only from a result for a peer still eligible to move.
		peer, ok := user.MovePeers[row.PeerID]
		if !ok || meshMovePeerRefusal(peer.Groups) != "" {
			continue
		}
		if success && (user.Authority.Mode != authorityEnforce ||
			!slices.Contains(user.MoveGroups, view.From) || !slices.Contains(user.MoveGroups, view.To) ||
			(!slices.Contains(peer.Groups, view.From) && !slices.Contains(peer.Groups, view.To))) {
			continue
		}
		state, notice := "", ""
		if success {
			state, notice = "saved_review", meshMoveReceiptNotice
		}
		payload, err := json.Marshal(struct {
			From   string `json:"from_group"`
			To     string `json:"to_group"`
			Error  string `json:"error,omitempty"`
			State  string `json:"confirmation_state,omitempty"`
			Notice string `json:"notice,omitempty"`
		}{view.From, view.To, view.Error, state, notice})
		if err != nil {
			continue
		}
		view.JSON = string(payload)
		user.MoveReviews[row.PeerID] = view
	}
}
