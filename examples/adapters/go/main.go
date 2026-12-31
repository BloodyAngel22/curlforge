// CurlForge Protocol v1 example adapter (Go standard library only).
//
// Converts a synthetic JSON report configuration into a validated CurlForge
// cURL template with typed variables and a Secret authentication token.
package main

import (
	"encoding/json"
	"fmt"
	"io"
	"os"
	"regexp"
	"strconv"
	"strings"
)

const protocolVersion = 1

var (
	datePattern   = regexp.MustCompile(`^\d{4}-\d{2}-\d{2}$`)
	numberPattern = regexp.MustCompile(`^-?\d+(\.\d+)?$`)
	varRefPattern = regexp.MustCompile(`^\{\{([a-zA-Z_][a-zA-Z0-9_]*)\}\}$`)
)

type protocolRequest struct {
	ProtocolVersion int `json:"protocol_version"`
	Input           struct {
		Format  string `json:"format"`
		Content string `json:"content"`
	} `json:"input"`
}

type variableSpec struct {
	Name  string  `json:"name"`
	Type  string  `json:"type"`
	Value *string `json:"value,omitempty"`
}

type requestSpec struct {
	Name      string         `json:"name"`
	Curl      string         `json:"curl"`
	Variables []variableSpec `json:"variables"`
}

type protocolError struct {
	Code    string `json:"code"`
	Message string `json:"message"`
}

type protocolResponse struct {
	ProtocolVersion int            `json:"protocol_version"`
	Status          string         `json:"status"`
	Request         *requestSpec   `json:"request,omitempty"`
	Error           *protocolError `json:"error,omitempty"`
	Warnings        []string       `json:"warnings"`
}

type reportConfig struct {
	Name        string         `json:"name"`
	Endpoint    string         `json:"endpoint"`
	Method      string         `json:"method"`
	Token       *string        `json:"token"`
	ResourceID  any            `json:"resource_id"`
	DateFrom    *string        `json:"date_from"`
	DateTo      *string        `json:"date_to"`
	ExtraParams map[string]any `json:"extra_params"`
}

func errorResponse(code, message string) protocolResponse {
	return protocolResponse{
		ProtocolVersion: protocolVersion,
		Status:          "error",
		Error:           &protocolError{Code: code, Message: message},
		Warnings:        []string{},
	}
}

func shellSingleQuote(value string) string {
	return "'" + strings.ReplaceAll(value, "'", `'"'"'`) + "'"
}

func isPlaceholder(value string) bool {
	return varRefPattern.MatchString(value)
}

func stringifyScalar(raw any) (string, bool) {
	switch v := raw.(type) {
	case string:
		return strings.TrimSpace(v), true
	case json.Number:
		return v.String(), true
	case float64:
		return strconv.FormatFloat(v, 'f', -1, 64), true
	default:
		return "", false
	}
}

func optionalValue(raw string) *string {
	trimmed := strings.TrimSpace(raw)
	if trimmed == "" || isPlaceholder(trimmed) {
		return nil
	}
	return &trimmed
}

// convert обработывает один запрос Protocol v1 и возвращает детерминированный ответ.
func convert(rawInput []byte) protocolResponse {
	var envelope protocolRequest
	if err := json.Unmarshal(rawInput, &envelope); err != nil {
		return errorResponse("invalid_protocol_input", "Standard input is not valid Protocol v1 JSON.")
	}
	if envelope.ProtocolVersion != protocolVersion {
		return errorResponse("unsupported_protocol", "Only protocol_version 1 is supported by this adapter.")
	}

	content := strings.TrimSpace(envelope.Input.Content)
	if content == "" {
		return errorResponse("empty_input", "Paste a JSON configuration object before converting.")
	}

	dec := json.NewDecoder(strings.NewReader(content))
	dec.UseNumber()
	var cfg reportConfig
	if err := dec.Decode(&cfg); err != nil {
		return errorResponse("invalid_json", "Source content is not valid JSON.")
	}

	endpoint := strings.TrimSpace(cfg.Endpoint)
	if endpoint == "" {
		return errorResponse("missing_endpoint", "Required string field 'endpoint' is missing.")
	}
	if strings.HasPrefix(endpoint, "-") ||
		(!strings.HasPrefix(endpoint, "http://") && !strings.HasPrefix(endpoint, "https://")) {
		return errorResponse("invalid_endpoint", "Field 'endpoint' must start with http:// or https://.")
	}

	method := strings.ToUpper(strings.TrimSpace(cfg.Method))
	if method == "" {
		method = "POST"
	}
	if method != "GET" && method != "POST" {
		return errorResponse("unsupported_method", fmt.Sprintf("HTTP method '%s' is not supported (use GET or POST).", method))
	}

	if cfg.ResourceID == nil {
		return errorResponse("missing_resource_id", "Required field 'resource_id' is missing.")
	}
	resourceText, ok := stringifyScalar(cfg.ResourceID)
	if !ok || resourceText == "" {
		return errorResponse("invalid_resource_id", "Field 'resource_id' must be numeric or '{{resourceId}}'.")
	}
	if !isPlaceholder(resourceText) && !numberPattern.MatchString(resourceText) {
		return errorResponse("invalid_resource_id", "Field 'resource_id' must be numeric or '{{resourceId}}'.")
	}

	warnings := []string{}
	variables := make([]variableSpec, 0, 4)

	var tokenVal *string
	if cfg.Token != nil {
		tokenVal = optionalValue(*cfg.Token)
	} else {
		warnings = append(warnings, "No 'token' field found; fill in 'apiToken' before sending.")
	}
	variables = append(variables, variableSpec{
		Name:  "apiToken",
		Type:  "secret",
		Value: tokenVal,
	})
	variables = append(variables, variableSpec{
		Name:  "resourceId",
		Type:  "number",
		Value: optionalValue(resourceText),
	})

	if cfg.DateFrom != nil {
		df := strings.TrimSpace(*cfg.DateFrom)
		if df != "" && !isPlaceholder(df) && !datePattern.MatchString(df) {
			return errorResponse("invalid_date", "Field 'date_from' must use YYYY-MM-DD format.")
		}
		variables = append(variables, variableSpec{Name: "dateFrom", Type: "date", Value: optionalValue(df)})
	}
	if cfg.DateTo != nil {
		dt := strings.TrimSpace(*cfg.DateTo)
		if dt != "" && !isPlaceholder(dt) && !datePattern.MatchString(dt) {
			return errorResponse("invalid_date", "Field 'date_to' must use YYYY-MM-DD format.")
		}
		variables = append(variables, variableSpec{Name: "dateTo", Type: "date", Value: optionalValue(dt)})
	}

	name := strings.TrimSpace(cfg.Name)
	if name == "" {
		name = "JSON Report Request"
	}

	var curlCmd string
	if method == "POST" {
		const resourceSentinel = "__CURLFORGE_RESOURCE_ID_PLACEHOLDER__"
		body := map[string]any{
			"resource_id": resourceSentinel,
		}
		if cfg.DateFrom != nil {
			body["date_from"] = "{{dateFrom}}"
		}
		if cfg.DateTo != nil {
			body["date_to"] = "{{dateTo}}"
		}
		for k, v := range cfg.ExtraParams {
			if k != "" {
				body[k] = v
			}
		}
		encoded, err := json.Marshal(body)
		if err != nil {
			return errorResponse("encoding_failed", "Failed to serialize request body JSON.")
		}
		bodyText := strings.Replace(string(encoded), `"`+resourceSentinel+`"`, "{{resourceId}}", 1)
		curlCmd = fmt.Sprintf(
			"curl -X POST --url %s -H 'Authorization: Bearer {{apiToken}}' -H 'Content-Type: application/json' -H 'Accept: application/json' --data-raw %s",
			shellSingleQuote(endpoint),
			shellSingleQuote(bodyText),
		)
	} else {
		parts := []string{
			fmt.Sprintf("curl -G --url %s", shellSingleQuote(endpoint)),
			"-H 'Authorization: Bearer {{apiToken}}'",
			"-H 'Accept: application/json'",
			"--data-urlencode 'resource_id={{resourceId}}'",
		}
		if cfg.DateFrom != nil {
			parts = append(parts, "--data-urlencode 'date_from={{dateFrom}}'")
		}
		if cfg.DateTo != nil {
			parts = append(parts, "--data-urlencode 'date_to={{dateTo}}'")
		}
		for k, v := range cfg.ExtraParams {
			if k != "" {
				parts = append(parts, fmt.Sprintf("--data-urlencode %s", shellSingleQuote(fmt.Sprintf("%s=%v", k, v))))
			}
		}
		curlCmd = strings.Join(parts, " ")
	}

	return protocolResponse{
		ProtocolVersion: protocolVersion,
		Status:          "success",
		Request: &requestSpec{
			Name:      name,
			Curl:      curlCmd,
			Variables: variables,
		},
		Warnings: warnings,
	}
}

func main() {
	raw, err := io.ReadAll(os.Stdin)
	if err != nil {
		_ = json.NewEncoder(os.Stdout).Encode(errorResponse("read_failed", "Failed to read standard input."))
		return
	}
	resp := convert(raw)
	enc := json.NewEncoder(os.Stdout)
	enc.SetEscapeHTML(false)
	_ = enc.Encode(resp)
}
