package main

import (
	"encoding/json"
	"strings"
	"testing"
)

func wrapV1(proto int, content string) []byte {
	payload := map[string]any{
		"protocol_version": proto,
		"input": map[string]any{
			"format":  "json",
			"content": content,
		},
	}
	b, _ := json.Marshal(payload)
	return b
}

func TestConvertsValidPostConfigAndKeepsSecretOutOfCurl(t *testing.T) {
	cfg := `{
		"name": "Weekly Summary",
		"endpoint": "https://api.example.com/v1/statistics",
		"method": "POST",
		"token": "very-secret-demo-token",
		"resource_id": 2048,
		"date_from": "2026-12-01",
		"date_to": "2026-12-31",
		"extra_params": {"group_by": "day"}
	}`
	resp := convert(wrapV1(1, cfg))
	if resp.Status != "success" || resp.Request == nil {
		t.Fatalf("expected success response, got %+v", resp)
	}
	if strings.Contains(resp.Request.Curl, "very-secret-demo-token") {
		t.Fatalf("secret leaked into curl template: %s", resp.Request.Curl)
	}
	if !strings.Contains(resp.Request.Curl, "{{apiToken}}") {
		t.Fatalf("expected {{apiToken}} placeholder in curl: %s", resp.Request.Curl)
	}
	if !strings.Contains(resp.Request.Curl, `"resource_id":{{resourceId}}`) {
		t.Fatalf("expected bare numeric {{resourceId}} placeholder in curl: %s", resp.Request.Curl)
	}
	foundSecret := false
	for _, v := range resp.Request.Variables {
		if v.Name == "apiToken" && v.Type == "secret" && v.Value != nil && *v.Value == "very-secret-demo-token" {
			foundSecret = true
		}
	}
	if !foundSecret {
		t.Fatalf("expected secret apiToken variable, got %+v", resp.Request.Variables)
	}
}

func TestRejectsUnsupportedProtocolVersion(t *testing.T) {
	resp := convert(wrapV1(2, `{"endpoint":"https://api.example.com","resource_id":1}`))
	if resp.Status != "error" || resp.Error == nil || resp.Error.Code != "unsupported_protocol" {
		t.Fatalf("expected unsupported_protocol error, got %+v", resp)
	}
}

func TestRejectsInvalidInputAndFlagLikeEndpoint(t *testing.T) {
	cases := []struct {
		name    string
		content string
		code    string
	}{
		{"invalid json", "{broken", "invalid_json"},
		{"empty input", "   ", "empty_input"},
		{"missing endpoint", `{"resource_id":1}`, "missing_endpoint"},
		{"flag endpoint", `{"endpoint":"--output=/tmp/x","resource_id":1}`, "invalid_endpoint"},
		{"missing resource id", `{"endpoint":"https://api.example.com"}`, "missing_resource_id"},
		{"invalid date", `{"endpoint":"https://api.example.com","resource_id":1,"date_from":"12/31/2026"}`, "invalid_date"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			resp := convert(wrapV1(1, tc.content))
			if resp.Status != "error" || resp.Error == nil || resp.Error.Code != tc.code {
				t.Fatalf("expected error code %s, got %+v", tc.code, resp)
			}
		})
	}
}
