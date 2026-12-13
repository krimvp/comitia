package httpapi

import (
	"context"
	"errors"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/krimvp/comitia/pkg/comitia"
)

func TestAmbiguousBearerRejected(t *testing.T) {
	r := httptest.NewRequest("POST", "/v1/contexts/list", strings.NewReader("{}"))
	r.Header.Add("Authorization", "Bearer reader")
	r.Header.Add("Authorization", "Bearer other")
	r.Header.Set("Content-Type", "application/json")
	w := httptest.NewRecorder()
	NewHandler(discoveryAPI{}).ServeHTTP(w, r)
	if w.Code != 401 || w.Header().Get("WWW-Authenticate") == "" {
		t.Fatalf("status %d challenge %q", w.Code, w.Header().Get("WWW-Authenticate"))
	}
}

func TestConversationRoles(t *testing.T) {
	_, c, owner, one, _ := administrationServer(t)
	ctx := context.Background()
	two, err := c.CreateContext(ctx, owner.Token, comitia.CreateContextInput{WorkspaceID: one.WorkspaceID, Name: "another"})
	if err != nil {
		t.Fatal(err)
	}
	input := comitia.RoleInput{ContextID: one.ID, Name: "Morgan", Role: "observer", TTLSeconds: 3600}
	observer, err := c.AssignRole(ctx, owner.Token, input)
	if err != nil || observer.Token == "" {
		t.Fatalf("assign: %v", err)
	}
	token := observer.Token
	me, err := c.ContextAccess(ctx, token, one.ID, "")
	if err != nil || me.Admin || me.CanPost || len(me.Grants) != 1 || me.Grants[0] != observer.Grant {
		t.Fatalf("access: %+v %v", me, err)
	}
	forbidden := func(err error) {
		t.Helper()
		if !errors.Is(err, comitia.ErrForbidden) {
			t.Fatalf("want forbidden, got %v", err)
		}
	}
	_, err = c.AssignRole(ctx, token, input)
	forbidden(err)
	_, err = c.ContextAccess(ctx, token, one.ID, owner.Session.ID)
	forbidden(err)
	_, err = c.GetContext(ctx, token, two.ID)
	forbidden(err)
	note := comitia.MessageInput{Body: "Please pause", DedupeKey: "note", RecipientSessionIDs: []string{owner.Session.ID}}
	_, err = c.AppendMessage(ctx, token, one.ID, note)
	forbidden(err)
	input.Name = ""
	input.SessionID = me.SessionID
	input.Role = "facilitator"
	if _, err = c.AssignRole(ctx, owner.Token, input); !errors.Is(err, comitia.ErrConflict) {
		t.Fatalf("duplicate: %v", err)
	}
	input.ContextID = two.ID
	role, err := c.AssignRole(ctx, owner.Token, input)
	if err != nil || role.Token != "" {
		t.Fatalf("existing session: %v", err)
	}
	access, err := c.ContextAccess(ctx, owner.Token, two.ID, me.SessionID)
	if err != nil || !access.CanPost || len(access.Grants) != 1 || access.Grants[0] != role.Grant {
		t.Fatalf("review: %+v %v", access, err)
	}
	m, err := c.AppendMessage(ctx, token, two.ID, note)
	if err != nil || m.SessionID != me.SessionID || m.Envelope.RecipientSessionIDs[0] != owner.Session.ID {
		t.Fatalf("guidance: %+v %v", m, err)
	}
	_, err = c.CreateTask(ctx, token, two.ID, comitia.TaskInput{Title: "no"})
	forbidden(err)
	forbidden(c.RevokeGrant(ctx, token, role.Grant.ID))
	if err = c.RevokeGrant(ctx, owner.Token, role.Grant.ID); err != nil {
		t.Fatal(err)
	}
	_, err = c.AppendMessage(ctx, token, two.ID, note)
	forbidden(err)
	_, err = c.GetContext(ctx, token, two.ID)
	forbidden(err)
	if _, err = c.GetContext(ctx, token, one.ID); err != nil {
		t.Fatal(err)
	}
	if err = c.RevokeSession(ctx, owner.Token, me.SessionID); err != nil {
		t.Fatal(err)
	}
	if _, err = c.GetContext(ctx, token, one.ID); !errors.Is(err, comitia.ErrUnauthenticated) {
		t.Fatal(err)
	}
}
