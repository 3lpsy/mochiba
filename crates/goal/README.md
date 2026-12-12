# mochiba-goal

The web client and gateway share the thread goal request, stop conditions, limits and
progress states here. A goal owns at most one outstanding turn. Only the gateway dispatches
that turn and checks its acknowledgement and final response.
