LIBRARIES := stdlib runtime avatar events
STANDALONE_LIBRARIES := operator
LIBRARY_SOURCES := $(LIBRARIES:%=%.zscheme)
LIBRARY_CIDS := $(LIBRARIES:%=%.cid)
STANDALONE_SOURCES := $(STANDALONE_LIBRARIES:%=%.zscheme)
STANDALONE_CIDS := $(STANDALONE_LIBRARIES:%=%.cid)
BOOTSTRAP := z.scheme
BOOTSTRAP_CID := $(BOOTSTRAP).cid

.PHONY: publish zscheme-cid z-cids fetch cids clean

# Publish the individual libraries, the standalone operator bindings, then
# their combined generic source. operator.zscheme is deliberately not part of
# the combined source: it is operator-specific and loaded as .z.operator.
publish: $(LIBRARY_CIDS) $(STANDALONE_CIDS) fetch

# Publish only the combined Operator startup source.
zscheme-cid: fetch

fetch: $(BOOTSTRAP_CID)
	@echo ".z.scheme!eval /ipfs/$$(cat $(BOOTSTRAP_CID))"

# Print the individual .z.<lib>!eval commands from the published CIDs.
# Unlike fetch, this does not touch the combined z.scheme source.
z-cids:
	@status=0; \
	for name in $(LIBRARIES) $(STANDALONE_LIBRARIES); do \
		file="$$name.cid"; \
		if [ -s "$$file" ]; then \
			printf '.z.%s!fetch /ipfs/%s\n' "$$name" "$$(cat "$$file")"; \
		else \
			printf 'z-cids: missing or empty %s\n' "$$file" >&2; \
			status=1; \
		fi; \
	done; \
	exit $$status

%.cid: %.zscheme
	@echo "Publishing $<..."
	@ipfs add -q --cid-version 1 "$<" | tee "$@"
	@echo "  -> $< : $$(cat $@)"

$(BOOTSTRAP): $(LIBRARY_SOURCES)
	cat $(LIBRARY_SOURCES) > "$@"

$(BOOTSTRAP_CID): $(BOOTSTRAP)
	@echo "Publishing $<..."
	@ipfs add -q --cid-version 1 "$<" | tee "$@"
	@echo "  -> $< : $$(cat $@)"

cids:
	@for file in $(LIBRARY_CIDS) $(STANDALONE_CIDS) $(BOOTSTRAP_CID); do \
		name=$$(basename "$$file" .cid); \
		if [ -f "$$file" ]; then \
			printf '%-30s %s\n' "$$name" "$$(cat "$$file")"; \
		else \
			printf '%-30s (not published)\n' "$$name"; \
		fi; \
	done

clean:
	@echo "Nothing to clean (keep .cid files in repo)"
