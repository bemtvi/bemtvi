-- The tag index is built once no matter how many callers race for it, and the
-- `<leader>fh` default map is overridable. Run with `bemtvi --test-plugin`.

local index = btv.help._index

btv.test.describe("btv.help index cache", function()
  btv.test.it("concurrent ensure() calls share one build", function()
    -- Two callers racing for the index (a `:help` and the picker source, say) used to
    -- each kick off a full runtimepath scan — every doc file read twice.
    local real = index.build
    local builds = 0
    index.build = function()
      builds = builds + 1
      return real()
    end
    index.invalidate()
    local a, b = index.ensure(), index.ensure()
    btv.await(a)
    btv.await(b)
    index.build = real
    btv.test.expect(builds).to_be(1)
  end)

  btv.test.it("invalidate() forces the next ensure() to rebuild", function()
    local first = btv.await(index.ensure())
    btv.test.expect(btv.await(index.ensure()) == first).to_be(true) -- cached
    index.invalidate()
    btv.test.expect(btv.await(index.ensure()) == first).to_be(false) -- rebuilt
  end)
end)

btv.test.describe("btv.help <leader>fh", function()
  btv.test.it("is a default map a user's own map replaces", function(t)
    local hit = false
    btv.keymap.set("n", "\\fh", function()
      hit = true
    end)
    t:feed("\\fh")
    btv.test.expect(hit).to_be(true)
    btv.test.expect(btv._picker == nil).to_be(true)
  end)
end)
