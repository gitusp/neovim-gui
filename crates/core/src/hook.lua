local chan = ...
local group = vim.api.nvim_create_augroup("neovim_gui", {})
local function on(events, callback)
	vim.api.nvim_create_autocmd(events, { group = group, callback = callback })
end

local before, after
local function send_text(b, a)
	if b == before and a == after then
		return
	end
	before, after = b, a
	vim.rpcnotify(chan, "neovim_gui_text", b, a)
end

local function update()
	local mode = vim.api.nvim_get_mode().mode:sub(1, 1)
	local line, col
	if mode == "i" then
		line, col = vim.api.nvim_get_current_line(), vim.api.nvim_win_get_cursor(0)[2]
	elseif mode == "c" and vim.fn.getcmdtype():find("^[/?@]$") then
		line, col = vim.fn.getcmdline(), vim.fn.getcmdpos() - 1
	else
		return send_text(nil, nil)
	end
	send_text(line:sub(1, col), line:sub(col + 1))
end

local stack = {}
on("CmdlineEnter", function()
	stack[#stack + 1] = { cmdtype = vim.v.event.cmdtype, before = before, after = after }
	vim.rpcnotify(chan, "neovim_gui_cmdtype", vim.v.event.cmdtype)
	update()
end)
on("CmdlineLeave", function()
	local left = table.remove(stack)
	local outer = stack[#stack]
	vim.rpcnotify(chan, "neovim_gui_cmdtype", outer and outer.cmdtype or "")
	if left then
		send_text(left.before, left.after)
	end
end)
on({ "ModeChanged", "CursorMovedI", "TextChangedI", "TextChangedP", "CmdlineChanged", "CursorMovedC" }, update)
update()
