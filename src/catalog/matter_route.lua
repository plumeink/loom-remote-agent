-- The host has already resolved trusted replies and excluded ineligible recipients.
return function(ctx)
    local hit
    for _, c in ipairs(ctx.candidates) do
        if c.exact_ref or c.expected_form then
            if hit and hit ~= c.slot then
                return {kind = "receive", reason = "ambiguous"}
            end
            hit = c.slot
        end
    end
    if hit then
        return {kind = "continue", slot = hit, reason = "matched"}
    end
    return {kind = "receive", reason = "unknown"}
end
